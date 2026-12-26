//! `/session/N`: a session's handoff, its numbers and its log (#499).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use nomd_core::metrics::{Injection, MissEntry, SessionStats};
use nomd_core::session_log::{Call, CallVia, Change, Entry};
use nomd_core::{Event, Rule, Store, render};

use super::handoff::{open_session_card, session_card};
use super::history::{before_after, event_object};
use super::i18n::{t, tf};
use super::layout::{checked, esc, layout, select};
use super::query::{Params, encode};
use super::{Res, no_page};

/// `/session/N`: the session's handoff (or its draft, if open), its numbers
/// and its log (#499, [`log_section`]).
pub(super) fn session(store: &Store, id: i64, q: &Params) -> Res {
    let (Some(s), Some(st)) = (store.get_session(id)?, store.session_stat(id)?) else {
        return Err(no_page());
    };
    let mut c = String::new();
    c.push_str(&if s.ended_at.is_none() && s.summary.is_none() {
        open_session_card(store, &s)?
    } else {
        session_card(&s, store.handoffs_without_room()?.contains(&id))
    });

    let _ = write!(
        c,
        "<section><h2>{}</h2><dl class=\"facts\">\
         <dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd></dl>",
        t("Numbers"),
        t("Context"),
        {
            // The sum of the log's entries of context (#212), subagents'
            // included.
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
        },
        t("Items given"),
        tf(
            "{}: {} hit, {} read, {} noise",
            &[&st.injected, &st.hits, &st.read, &st.noise]
        ),
        t("Missed"),
        if st.missed.is_empty() {
            t("none").to_owned()
        } else {
            st.missed
                .iter()
                .map(|i| format!("<a href=\"/item/{i}\">#{i}</a>"))
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    if st.by_signal.keys().any(Option::is_some) {
        let _ = write!(
            c,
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
    }
    c.push_str("</section>");

    c.push_str(&log_section(store, id, &st, q)?);
    Ok(layout(store, &tf("Session {}", &[&id]), "sessions", "", &c))
}

/// Entries of the session's log on one page of `/session/N`.
const LOG_PAGE: usize = 300;

/// Which entries of the session's log the page shows: by kind (`show`:
/// `calls`, `context`, `changes`; none given, all), by item (`item`), by
/// conversation (`who`: `main` or a subagent's id), and the page.
struct LogFilter {
    calls: bool,
    context: bool,
    changes: bool,
    item: Option<i64>,
    who: Option<String>,
    page: usize,
}

impl LogFilter {
    fn from(q: &Params) -> Self {
        let show: Vec<&str> = q.all("show").collect();
        let all = show.is_empty();
        Self {
            calls: all || show.contains(&"calls"),
            context: all || show.contains(&"context"),
            changes: all || show.contains(&"changes"),
            item: q
                .get("item")
                .and_then(|i| i.trim_start_matches('#').parse().ok()),
            who: q.get("who").map(str::to_owned),
            page: q
                .get("page")
                .and_then(|p| p.parse().ok())
                .filter(|p| *p > 0)
                .unwrap_or(1),
        }
    }

    fn filtered(&self) -> bool {
        !(self.calls && self.context && self.changes) || self.item.is_some() || self.who.is_some()
    }

    fn keeps(&self, e: &Entry) -> bool {
        let kind = match e {
            Entry::Call(_) => self.calls,
            Entry::Context(_) => self.context,
            Entry::Change(_) => self.changes,
        };
        let who = match self.who.as_deref() {
            None => true,
            Some("main") => e.agent().is_none(),
            Some(a) => e.agent() == Some(a),
        };
        kind && who && self.item.is_none_or(|n| about_item(e, n))
    }

    /// The query string of this filter on page `page`.
    fn query(&self, page: usize) -> String {
        let mut q = Vec::new();
        if self.filtered() {
            for (on, name) in [
                (self.calls, "calls"),
                (self.context, "context"),
                (self.changes, "changes"),
            ] {
                if on {
                    q.push(format!("show={name}"));
                }
            }
        }
        if let Some(n) = self.item {
            q.push(format!("item={n}"));
        }
        if let Some(w) = &self.who {
            q.push(format!("who={}", encode(w)));
        }
        q.push(format!("page={page}"));
        q.join("&amp;")
    }
}

/// Whether a log entry is about item `n`: given or pulled, changed (its
/// links, files and topics included), or named in a call's arguments (an
/// id of a tool, a number of a command, `#n` in a message).
fn about_item(e: &Entry, n: i64) -> bool {
    match e {
        Entry::Context(j) => j.target_type == "item" && j.target_id == n,
        Entry::Change(c) => event_items(&c.event).contains(&n),
        Entry::Call(c) => c
            .args
            .as_deref()
            .is_some_and(|a| call_items(c.via, a).contains(&n)),
    }
}

/// The items an event is about (`events.target_id`: `N`, `src:dst:kind`,
/// `N:value`).
fn event_items(e: &Event) -> Vec<i64> {
    let id = &e.target_id;
    match e.target_type.as_str() {
        "item" => id.parse().ok().into_iter().collect(),
        "ref" | "tag" => id
            .split(':')
            .next()
            .and_then(|n| n.parse().ok())
            .into_iter()
            .collect(),
        "link" => id
            .split(':')
            .take(2)
            .filter_map(|n| n.parse().ok())
            .collect(),
        _ => Vec::new(),
    }
}

/// Keys of a tool's arguments that hold item ids. `id` is also a rule's
/// (`update_rule`), a session's (`close_handoff`) and a Markdown file's
/// (`md_read`): those calls match the item of the same number.
const ID_KEYS: &[&str] = &[
    "id",
    "item",
    "item_id",
    "src",
    "dst",
    "parent_id",
    "ids",
    "notes",
];

/// The items a call's arguments name.
fn call_items(via: CallVia, args: &str) -> Vec<i64> {
    let number = |s: &str| s.trim().trim_start_matches('#').parse::<i64>().ok();
    match via {
        CallVia::Mcp => {
            fn ids(
                v: &serde_json::Value,
                number: &dyn Fn(&str) -> Option<i64>,
                out: &mut Vec<i64>,
            ) {
                match v {
                    serde_json::Value::Number(n) => out.extend(n.as_i64()),
                    serde_json::Value::String(s) => out.extend(number(s)),
                    serde_json::Value::Array(a) => a.iter().for_each(|v| ids(v, number, out)),
                    _ => {}
                }
            }
            let mut out = Vec::new();
            if let Ok(serde_json::Value::Object(o)) = serde_json::from_str(args) {
                for (k, v) in &o {
                    if ID_KEYS.contains(&k.as_str()) {
                        ids(v, &number, &mut out);
                    }
                }
            }
            out
        }
        // The numbers of the command line, but an option's value.
        CallVia::Cli => {
            let words: Vec<&str> = args.split_whitespace().collect();
            words
                .iter()
                .enumerate()
                .filter(|(i, _)| *i == 0 || !words[i - 1].starts_with('-'))
                .filter_map(|(_, w)| number(w))
                .collect()
        }
        // `#N` in the message.
        CallVia::Hook => args
            .split(|c: char| !(c.is_ascii_digit() || c == '#'))
            .filter(|w| w.starts_with('#'))
            .filter_map(number)
            .collect(),
    }
}

/// The session's log (#499): every call, every entry of context and every
/// change, in order, filtered and a page at a time.
fn log_section(store: &Store, id: i64, st: &SessionStats, q: &Params) -> Res {
    let log = store.session_log(id)?;
    let f = LogFilter::from(q);
    let mut c = format!(
        "<section id=\"log\"><h2>{} <span class=\"count\">{}</span></h2><p class=\"note\">{}</p>",
        t("Log"),
        log.len(),
        t(
            "Everything that happened in this session, in order. Calls: each nomd tool the \
           agent called over MCP (<code>MCP show</code>) with its arguments, each command it \
           ran (<code>nomd show</code>) and each hook (<code>SessionStart</code> with its \
           source, the message, <code>Stop</code> at the end of a turn, a compaction, a \
           subagent's start and end), with what it failed with, what its answer weighed and \
           the commits a hook saw; calls that only read are here too. Context: everything \
           nomd put into the conversation (entries, and pieces of text such as the guide, a \
           heading, the Stop request or the one-line hints the MCP tools give on starting \
           and closing work), under what brought it; What shows exactly the \
           text that went in (a title line only, or the whole entry: open it to read), and a \
           title line does not count as given, neither hit nor noise. An item is not given \
           twice in one context window; after a compaction the window starts over. \
           Changes: everything the session wrote, and the claims nomd let go when it or a \
           subagent ended. Calls are recorded from schema v24 on; entries of the \
           same second from two conversations may interleave."
        )
    );
    let (mut calls, mut context, mut changes) = (0, 0, 0);
    let mut agents: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &log {
        match e {
            Entry::Call(_) => calls += 1,
            Entry::Context(_) => context += 1,
            Entry::Change(_) => changes += 1,
        }
        if let Some(a) = e.agent() {
            *agents.entry(a).or_default() += 1;
        }
    }
    let shown: Vec<&Entry> = log.iter().filter(|e| f.keeps(e)).collect();
    let pages = shown.len().div_ceil(LOG_PAGE).max(1);
    let page = f.page.min(pages);
    let _ = write!(
        c,
        "<p class=\"count-line\">{}",
        tf(
            "{} calls, {} context entries, {} changes",
            &[&calls, &context, &changes]
        )
    );
    if f.filtered() {
        let _ = write!(c, "; {}", tf("{} match the filter", &[&shown.len()]));
    }
    if pages > 1 {
        let _ = write!(c, "; {}", tf("page {} of {}", &[&page, &pages]));
    }
    c.push_str("</p>");

    // The filter.
    let _ = write!(
        c,
        "<form class=\"filters\" method=\"get\" action=\"/session/{id}#log\">\
         <fieldset><legend>{}</legend>",
        t("Show")
    );
    for (on, name, label) in [
        (f.calls, "calls", t("calls")),
        (f.context, "context", t("context")),
        (f.changes, "changes", t("changes")),
    ] {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"show\" value=\"{name}\"{}> {label}</label>",
            checked(on && f.filtered())
        );
    }
    c.push_str("</fieldset>");
    let _ = write!(
        c,
        "<label>{} <input type=\"text\" name=\"item\" size=\"6\" value=\"{}\" \
         placeholder=\"#N\"></label>",
        t("About item"),
        f.item.map(|n| n.to_string()).unwrap_or_default()
    );
    let mut whos: Vec<(String, String)> =
        vec![("main".to_owned(), t("main conversation").to_owned())];
    whos.extend(
        agents
            .iter()
            .map(|(a, n)| (a.to_string(), format!("{} ({n})", tf("subagent {}", &[a])))),
    );
    c.push_str(&select(
        "who",
        t("Conversation"),
        t("any"),
        f.who.as_deref(),
        whos.iter().map(|(v, l)| (v.as_str(), l.as_str())),
    ));
    let _ = write!(
        c,
        "<button>{}</button> <a href=\"/session/{id}#log\">{}</a></form>",
        t("Apply"),
        t("Clear")
    );

    let pager = if pages > 1 {
        let mut p = format!("<nav class=\"pager\">{} ", t("Page"));
        for n in 1..=pages {
            if n == page {
                let _ = write!(p, "<strong>{n}</strong> ");
            } else {
                let _ = write!(p, "<a href=\"/session/{id}?{}#log\">{n}</a> ", f.query(n));
            }
        }
        p.push_str("</nav>");
        p
    } else {
        String::new()
    };
    c.push_str(&pager);
    if shown.is_empty() {
        let _ = write!(
            c,
            "<p class=\"empty\">{}</p></section>",
            if log.is_empty() {
                t("Nothing was recorded in this session.")
            } else {
                t("Nothing in this session matches the filter.")
            }
        );
        return Ok(c);
    }
    let from = (page - 1) * LOG_PAGE;
    let rows = &shown[from..(from + LOG_PAGE).min(shown.len())];

    // What the agent went for without being given it, the first time,
    // whatever page shows it: the entry the metrics count as the miss
    // (#428), the main conversation's first pull of the item in full or its
    // first change of it, whichever came first by the order the metrics go
    // by (#441), which is not always the log's (by time first). A
    // subagent's pull or change and a title line are no miss.
    let mut misses: BTreeSet<i64> = BTreeSet::new();
    let mut missed_changes: BTreeSet<i64> = BTreeSet::new();
    for entry in st.miss_entries.values() {
        match *entry {
            MissEntry::Pull(j) => misses.insert(j),
            MissEntry::Change(event) => missed_changes.insert(event),
        };
    }
    // The context window the page starts in.
    let context_of = |e: &&Entry| match e {
        Entry::Context(j) => Some(j.epoch),
        _ => None,
    };
    let mut epoch = shown[..from]
        .iter()
        .rev()
        .find_map(context_of)
        .or_else(|| shown.iter().find_map(context_of))
        .unwrap_or_default();

    let rules: BTreeMap<i64, Rule> = store
        .list_rules(true)?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    let mut titles: BTreeMap<i64, String> = BTreeMap::new();
    let _ = write!(
        c,
        "<table class=\"context log\"><thead><tr><th>{}</th><th>{}</th><th>{}</th>\
         <th>{}</th><th class=\"num\">{}</th><th class=\"num\">{}</th>\
         <th>{}</th></tr></thead><tbody>",
        t("When"),
        t("How"),
        t("What"),
        t("Signals"),
        t("Score"),
        t("Tokens"),
        t("Outcome")
    );
    let mut message: Option<&str> = None;
    // Right after the message hook's call, which shows the message.
    let mut after_message = false;
    for e in rows {
        match e {
            Entry::Call(call) => {
                after_message = call.via == CallVia::Hook && call.name == "UserPromptSubmit";
                c.push_str(&call_row(call));
            }
            Entry::Change(ch) => {
                c.push_str(&change_row(ch, missed_changes.contains(&ch.event.id)));
            }
            Entry::Context(j) => {
                // The message a run of prompt entries answered, once above
                // them, unless its hook's call just showed it.
                let m = j.message.as_deref();
                let shown_above = after_message && j.via.as_deref() == Some("UserPromptSubmit");
                if let Some(text) = m.filter(|_| m != message && !shown_above) {
                    let _ = write!(
                        c,
                        "<tr class=\"message\"><td colspan=\"7\">{}: <q>{}</q></td></tr>",
                        t("Message"),
                        esc(text)
                    );
                }
                message = m;
                if j.epoch != epoch {
                    epoch = j.epoch;
                    let _ = write!(
                        c,
                        "<tr class=\"reset\"><td colspan=\"7\">{}</td></tr>",
                        tf(
                            "Context window {}: the conversation was compacted, everything may \
                             come again",
                            &[&epoch]
                        )
                    );
                }
                c.push_str(&context_row(store, j, st, &misses, &rules, &mut titles));
            }
        }
    }
    c.push_str("</tbody></table>");
    c.push_str(&pager);
    c.push_str("</section>");
    Ok(c)
}

/// A call's row in the session's log. The message hook's shows the
/// message, as the line above what it brought.
fn call_row(call: &Call) -> String {
    let when = esc(&render::time(&call.at));
    let mut what = String::new();
    if call.via == CallVia::Hook && call.name == "UserPromptSubmit" {
        let text = call.args.as_deref().unwrap_or_default();
        let _ = write!(what, "{}: <q>{}</q>", t("Message"), esc(text));
        if crate::claude::automatic(text) {
            let _ = write!(
                what,
                " <span class=\"badge\">{}</span>",
                t("automatic message")
            );
        }
        what.push_str(&call_outcome(call));
        return format!(
            "<tr class=\"message call\"><td class=\"when\">{when}</td><td>UserPromptSubmit</td>\
             <td colspan=\"5\">{what}</td></tr>"
        );
    }
    let how = match call.via {
        CallVia::Mcp => format!("MCP {}", call.name),
        CallVia::Cli => format!("nomd {}", call.name),
        CallVia::Hook => call.name.clone(),
    };
    match (call.via, call.args.as_deref()) {
        (CallVia::Cli, Some(a)) => {
            let _ = write!(what, "<code>nomd {}</code>", esc(a));
        }
        (CallVia::Hook, Some(a)) => {
            let _ = write!(what, "<span class=\"muted\">{}</span>", esc(a));
        }
        (_, Some(a)) if a != "{}" => {
            let _ = write!(what, "<code>{}</code>", esc(a));
        }
        _ => {}
    }
    what.push_str(&call_outcome(call));
    format!(
        "<tr class=\"call\"><td class=\"when\">{when}</td><td>{}</td><td>{what}</td>\
         <td></td><td></td><td class=\"num\">{}</td><td></td></tr>",
        whose(esc(&how), call.agent.as_deref()),
        call.tokens.map_or_else(String::new, |t| t.to_string())
    )
}

/// What a call failed with, and the commits a hook saw.
fn call_outcome(call: &Call) -> String {
    let mut out = String::new();
    if let Some(e) = &call.error {
        let _ = write!(
            out,
            " <span class=\"badge oc-miss\">{}</span> <span class=\"muted\">{}</span>",
            t("failed"),
            esc(e)
        );
    }
    if let Some(commits) = &call.commits {
        let _ = write!(
            out,
            "<div class=\"commits\">{}<pre class=\"sent\">{}</pre></div>",
            t("Commits seen since the previous hook:"),
            esc(commits)
        );
    }
    out
}

/// A change's row in the session's log: what it was about, and the value
/// before and after. A claim nomd let go at the end says so. `miss`: the
/// change is the miss of its item, the main conversation working on it
/// before it was given (#428).
fn change_row(ch: &Change, miss: bool) -> String {
    let e = &ch.event;
    // A link, file or topic: what it is about, which says more than its
    // value before and after (#498). A link's goes in its name.
    let object = event_object(e, None);
    // A target shown as written, masked: a reference's or a topic's that
    // event_object could not read still holds its value (#498), masked
    // apart from the number and kind before it.
    let raw = || esc(&render::masked_target(&e.target_type, &e.target_id));
    let target = match e.target_type.as_str() {
        "item" => format!("<a href=\"/item/{0}\">#{0}</a>", esc(&e.target_id)),
        "link" => format!("{} {}", t("link"), object.clone().unwrap_or_else(raw)),
        // The number is the item's, read by event_object.
        "ref" | "tag" if object.is_some() => {
            let n = e.target_id.split(':').next().unwrap_or_default();
            format!("<a href=\"/item/{n}\">#{n}</a> {}", esc(&e.target_type))
        }
        "rule" => tf("rule R{}", &[&esc(&e.target_id)]),
        // A review round's writes (#431): the round has a page; a batch and
        // a candidate are named as the round's commands name them.
        "round" => format!(
            "<a href=\"/round/{0}\">{1}</a>",
            esc(&e.target_id),
            tf("review round {}", &[&esc(&e.target_id)])
        ),
        "round_batch" => tf("batch B{}", &[&esc(&e.target_id)]),
        "round_candidate" => tf("candidate C{}", &[&esc(&e.target_id)]),
        "session" => format!(
            "<a href=\"/session/{0}\">{1}</a>",
            esc(&e.target_id),
            tf("session {}", &[&esc(&e.target_id)])
        ),
        other => format!("{} {}", esc(other), raw()),
    };
    let action = match &e.field {
        Some(f) => format!("{} <code>{}</code>", esc(&e.action), esc(f)),
        None => esc(&e.action),
    };
    let how = if ch.by_nomd {
        format!(
            "<span class=\"muted\">{}</span>",
            t("released by nomd at the end")
        )
    } else {
        t("change").to_owned()
    };
    let reverted = if e.reverted_at.is_some() {
        " reverted"
    } else {
        ""
    };
    let outcome = if miss {
        format!("<span class=\"badge oc-miss\">{}</span>", t("miss"))
    } else {
        String::new()
    };
    format!(
        "<tr class=\"change{reverted}\"><td class=\"when\">{}</td><td>{}</td>\
         <td>{target} <span class=\"muted\">{action}</span> {}</td>\
         <td></td><td></td><td></td><td>{outcome}</td></tr>",
        esc(&render::time(&e.at)),
        whose(how, ch.agent.as_deref()),
        match object {
            Some(_) if e.target_type == "link" => String::new(),
            Some(o) => o,
            // What a topic merge keeps as the value before is the id of its
            // first event (#756), for the metrics: nothing to show (#779).
            None if e.target_type == "topic" && e.field.as_deref() == Some("merged_into") => {
                before_after(None, e.new_value.as_deref())
            }
            None => before_after(e.old_value.as_deref(), e.new_value.as_deref()),
        }
    )
}

/// An entry of context's row in the session's log.
fn context_row(
    store: &Store,
    j: &Injection,
    st: &SessionStats,
    misses: &BTreeSet<i64>,
    rules: &BTreeMap<i64, Rule>,
    titles: &mut BTreeMap<i64, String>,
) -> String {
    let what = what_cell(j, || match j.target_type.as_str() {
        "item" => {
            let title = titles.entry(j.target_id).or_insert_with(|| {
                store
                    .get_item(j.target_id)
                    .map(|i| i.title)
                    .unwrap_or_default()
            });
            format!(" {}", esc(title))
        }
        "rule" => rules.get(&j.target_id).map_or_else(String::new, |r| {
            format!(
                " <span class=\"muted\">{}</span>",
                esc(&nomd_core::text::cut(&r.text, 90))
            )
        }),
        _ => String::new(),
    });
    let badge = |o: &'static str| format!("<span class=\"badge oc-{o}\">{}</span>", t(o));
    let outcome = match (j.target_type.as_str(), j.origin.as_str()) {
        // A missed item, the first time the agent went for it.
        ("item", "pulled") if misses.contains(&j.id) => badge("miss"),
        ("item", "pulled") => String::new(),
        // A title line is not given: no outcome of its own.
        ("item", _) if j.title_only => String::new(),
        ("item", _) => st
            .outcomes
            .get(&j.target_id)
            .map_or_else(String::new, |o| badge(o.as_str())),
        _ => String::new(),
    };
    let signals: Vec<&str> = j.signals.iter().map(|s| s.as_str()).collect();
    format!(
        "<tr><td class=\"when\">{}</td><td>{}</td><td>{what}</td><td>{}</td>\
         <td class=\"num\">{}</td><td class=\"num\">{}</td><td>{outcome}</td></tr>",
        esc(&render::time(&j.at)),
        how(j),
        esc(&signals.join(", ")),
        j.score.map_or_else(String::new, |s| format!("{s:.1}")),
        j.tokens.map_or_else(String::new, |t| t.to_string()),
    )
}

/// What made an entry, and the subagent whose it is (#150).
fn whose(how: String, agent: Option<&str>) -> String {
    match agent {
        Some(a) => format!(
            "{how} <span class=\"muted\">({} {})</span>",
            t("subagent"),
            esc(a)
        ),
        None => how,
    }
}

/// The What cell of an entry of context in the session's log: what the entry
/// is about and exactly the text that went into the conversation (#92).
/// `label` gives the current title, for entries recorded before the text
/// was kept.
fn what_cell(j: &Injection, label: impl FnOnce() -> String) -> String {
    let id = j.target_id;
    let target = match j.target_type.as_str() {
        "item" => format!("<a href=\"/item/{id}\">#{id}</a>"),
        "rule" => tf("rule R{}", &[&id]),
        "session" => tf(
            "handoff of {}",
            &[&format!(
                "<a href=\"/session/{id}\">{}</a>",
                tf("session {}", &[&id])
            )],
        ),
        "text" => format!(
            "<span class=\"piece\">{}</span>",
            piece_label(j.piece.as_deref().unwrap_or_default())
        ),
        other => format!("{} {id}", esc(other)),
    };
    let Some(text) = j.text.as_deref().map(str::trim_end) else {
        return format!(
            "{target}{} <span class=\"muted\">{}</span>",
            label(),
            t("(text not recorded)")
        );
    };
    let lines = text.lines().count();
    if j.title_only {
        format!(
            "{target} <span class=\"muted\">{}</span>\
             <pre class=\"sent\">{}</pre>",
            t("title line only"),
            esc(text)
        )
    } else if lines <= 1 {
        format!("{target}<pre class=\"sent\">{}</pre>", esc(text))
    } else {
        format!(
            "{target} <span class=\"muted\">{}</span>\
             <details><summary><code>{}</code></summary><pre class=\"sent\">{}</pre></details>",
            tf("{} lines, {} characters", &[&lines, &text.chars().count()]),
            esc(text.lines().next().unwrap_or_default()),
            esc(text)
        )
    }
}

/// What a piece of text about no entry is (`Injection::piece`): each
/// piece nomd records has its own name (#406); one this nomd does not
/// know (recorded by another version) is just text.
fn piece_label(piece: &str) -> &'static str {
    use nomd_core::context::Piece;
    let Ok(piece) = piece.parse::<Piece>() else {
        return t("text");
    };
    match piece {
        Piece::Guide => t("usage guide"),
        Piece::Preamble => t("opening line"),
        Piece::Heading => t("heading"),
        Piece::Index => t("index line"),
        Piece::Now => t("current time"),
        Piece::Due => t("due dates"),
        Piece::Md => t("markdown files to convert"),
        Piece::Project => t("project brief"),
        Piece::OpenSession => t("open session"),
        Piece::Waiting => t("waiting line"),
        Piece::Note => t("note"),
        Piece::Verify => t("nomd verify"),
        Piece::MissedStart => t("notice of a start that did not come"),
        Piece::JudgeFailed => t("notice that the relevance judge failed"),
        Piece::Stop => t("Stop hook request"),
        Piece::Compact => t("compaction instructions"),
        Piece::Instructions => t("MCP server instructions"),
        Piece::Claim => t("claim with nothing related"),
        Piece::HintStart => t("hint to start the work"),
        Piece::HintDone => t("hint to close the work"),
        Piece::HintReview => t("hint to review the work"),
    }
}

/// The How cell of an entry of context in the session's log: what brought
/// it. Entries recorded before nomd kept it get the hook, or the tools that
/// could have pulled them, muted.
fn how(j: &Injection) -> String {
    if let Some(via) = &j.via {
        // A subagent's entry says whose it is (#150).
        return whose(esc(via), j.agent.as_deref());
    }
    let guess = match (j.origin.as_str(), j.target_type.as_str()) {
        ("start", _) => "SessionStart",
        ("stop", _) => "Stop",
        ("compact", _) => "PreCompact",
        ("prompt", _) => "UserPromptSubmit",
        ("pulled", "session") => t("MCP todo or nomd handoff"),
        ("pulled", _) => t("MCP show or nomd show"),
        (other, _) => other,
    };
    format!(
        "<span class=\"muted\" title=\"{}\">{}</span>",
        t("recorded before nomd kept the exact source"),
        esc(guess)
    )
}

#[cfg(test)]
mod tests;

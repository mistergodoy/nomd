//! The log of a session's page (#499): every call, every entry of context and
//! every change, in order, filtered and a page at a time.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use nomd_core::metrics::{Injection, MissEntry, SessionStats};
use nomd_core::session_log::{Call, CallVia, Change, Entry};
use nomd_core::{Event, EventTarget, Rule, Store, render};
use serde_json::Value;

use super::Res;
use super::history::{before_after, event_action, event_object};
use super::i18n::{t, tf};
use super::pieces::{
    checkbox, empty, esc, item_link, note, select, session_link, table, th, th_num,
};
use super::query::{Params, encode};

/// Entries of the log on one page.
const LOG_PAGE: usize = 300;

/// The hook of a message, as its call and its entries of context name it.
const MESSAGE_HOOK: &str = "UserPromptSubmit";

/// The log of session `id`, whose numbers are `st`.
pub(super) fn log_section(store: &Store, id: i64, st: &SessionStats, q: &Params) -> Res {
    let log = store.session_log(id)?;
    let mut f = LogFilter::from(q);
    let shown: Vec<&Entry> = log.iter().filter(|e| f.keeps(e)).collect();
    let pages = shown.len().div_ceil(LOG_PAGE).max(1);
    f.page = f.page.min(pages);
    let counts = Counts::of(&log);
    let mut c = format!(
        "<section id=\"log\"><h2>{} <span class=\"count\">{}</span></h2>{}",
        t("Log"),
        log.len(),
        note(t(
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
        ))
    );
    c.push_str(&count_line(&counts, &f, shown.len(), pages));
    c.push_str(&f.form(id, &counts.agents));
    let pager = pager(id, &f, pages);
    c.push_str(&pager);
    if shown.is_empty() {
        c.push_str(&empty(if log.is_empty() {
            t("Nothing was recorded in this session.")
        } else {
            t("Nothing in this session matches the filter.")
        }));
    } else {
        c.push_str(&log_table(store, st, &shown, f.page)?);
        c.push_str(&pager);
    }
    c.push_str("</section>");
    Ok(c)
}

/// How many entries of each kind the log has, and of each subagent, whatever
/// the filter shows.
struct Counts<'a> {
    calls: usize,
    context: usize,
    changes: usize,
    agents: BTreeMap<&'a str, usize>,
}

impl<'a> Counts<'a> {
    fn of(log: &'a [Entry]) -> Self {
        let mut n = Counts {
            calls: 0,
            context: 0,
            changes: 0,
            agents: BTreeMap::new(),
        };
        for e in log {
            match e {
                Entry::Call(_) => n.calls += 1,
                Entry::Context(_) => n.context += 1,
                Entry::Change(_) => n.changes += 1,
            }
            if let Some(a) = e.agent() {
                *n.agents.entry(a).or_default() += 1;
            }
        }
        n
    }
}

/// How many entries the log has, how many the filter shows, and which page
/// of them this is.
fn count_line(n: &Counts, f: &LogFilter, shown: usize, pages: usize) -> String {
    let mut c = format!(
        "<p class=\"count-line\">{}",
        tf(
            "{} calls, {} context entries, {} changes",
            &[&n.calls, &n.context, &n.changes]
        )
    );
    if f.filtered() {
        let _ = write!(c, "; {}", tf("{} match the filter", &[&shown]));
    }
    if pages > 1 {
        let _ = write!(c, "; {}", tf("page {} of {}", &[&f.page, &pages]));
    }
    c.push_str("</p>");
    c
}

/// The links to the pages of the log; none when it has one.
fn pager(id: i64, f: &LogFilter, pages: usize) -> String {
    if pages == 1 {
        return String::new();
    }
    let mut c = format!("<nav class=\"pager\">{} ", t("Page"));
    for n in 1..=pages {
        if n == f.page {
            let _ = write!(c, "<strong>{n}</strong> ");
        } else {
            let _ = write!(c, "<a href=\"/session/{id}?{}#log\">{n}</a> ", f.query(n));
        }
    }
    c.push_str("</nav>");
    c
}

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
            item: q.item("item"),
            who: q.get("who").map(str::to_owned),
            page: q.positive("page").unwrap_or(1),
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

    /// The form of the filter on session `id`'s page; `agents`: the
    /// subagents it had, with how many entries each.
    fn form(&self, id: i64, agents: &BTreeMap<&str, usize>) -> String {
        let mut c = format!(
            "<form class=\"filters\" method=\"get\" action=\"/session/{id}#log\">\
             <fieldset><legend>{}</legend>",
            t("Show")
        );
        for (on, name, label) in [
            (self.calls, "calls", t("calls")),
            (self.context, "context", t("context")),
            (self.changes, "changes", t("changes")),
        ] {
            c.push_str(&checkbox("show", name, on && self.filtered(), label));
        }
        let _ = write!(
            c,
            "</fieldset><label>{} <input type=\"text\" name=\"item\" size=\"6\" value=\"{}\" \
             placeholder=\"#N\"></label>",
            t("About item"),
            self.item.map(|n| n.to_string()).unwrap_or_default()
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
            self.who.as_deref(),
            whos.iter().map(|(v, l)| (v.as_str(), l.as_str())),
        ));
        let _ = write!(
            c,
            "<button>{}</button> <a href=\"/session/{id}#log\">{}</a></form>",
            t("Apply"),
            t("Clear")
        );
        c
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
        Entry::Call(c) => call_items(c).contains(&n),
    }
}

/// The items an event is about: of a link, both ends.
fn event_items(e: &Event) -> Vec<i64> {
    match e.target() {
        Some(EventTarget::Link { src, dst, .. }) => vec![src, dst],
        Some(target) => vec![target.item()],
        None => Vec::new(),
    }
}

/// Keys of a tool's arguments that hold item ids, whatever the tool.
const ID_KEYS: &[&str] = &[
    "src",
    "dst",
    "parent_id",
    "ids",
    "notes",
    "note",
    "note_ids",
];

/// The key of what a tool is about, and the names it also takes (the
/// `alias`es of the `id` parameters in `mcp/`). They do not say what it is:
/// `update_rule` takes its rule as `item_id` too (#846).
const OWN_ID_KEYS: &[&str] = &["id", "item", "item_id"];

/// The tools whose own id ([`OWN_ID_KEYS`]) is an item's. In the others it
/// is a rule's (`update_rule`), a session's (`close_handoff`) or a Markdown
/// file's (`md_read`) (#846).
const ITEM_TOOLS: &[&str] = &[
    "show",
    "start",
    "claim",
    "update_item",
    "set_status",
    "archive_item",
];

/// Whether the bare numbers of the command `name` are items: not a rule's,
/// a Markdown file's, a review round's or its candidate's, a session's, nor
/// how many items `todo` lists (#846).
fn numbers_are_items(name: &str) -> bool {
    !matches!(
        name.split(' ').next(),
        Some("rule" | "md" | "round" | "todo" | "summarize-session")
    )
}

/// The items a call's arguments name.
fn call_items(call: &Call) -> Vec<i64> {
    fn number(s: &str) -> Option<i64> {
        s.trim().trim_start_matches('#').parse().ok()
    }
    fn ids(v: &Value, out: &mut Vec<i64>) {
        match v {
            Value::Number(n) => out.extend(n.as_i64()),
            Value::String(s) => out.extend(number(s)),
            Value::Array(a) => a.iter().for_each(|v| ids(v, out)),
            _ => {}
        }
    }
    let Some(args) = call.args.as_deref() else {
        return Vec::new();
    };
    match call.via {
        CallVia::Mcp => {
            let item_tool = ITEM_TOOLS.contains(&call.name.as_str());
            let mut out = Vec::new();
            if let Ok(Value::Object(o)) = serde_json::from_str(args) {
                for (k, v) in &o {
                    let k = k.as_str();
                    if ID_KEYS.contains(&k) || (item_tool && OWN_ID_KEYS.contains(&k)) {
                        ids(v, &mut out);
                    }
                }
            }
            out
        }
        // The numbers of the command line, but an option's value; where they
        // are not items, only those written `#N`.
        CallVia::Cli => {
            let bare = numbers_are_items(&call.name);
            let words: Vec<&str> = args.split_whitespace().collect();
            words
                .iter()
                .enumerate()
                .filter(|(i, _)| *i == 0 || !words[i - 1].starts_with('-'))
                .filter(|(_, w)| bare || w.starts_with('#'))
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

/// Page `page` of the entries `shown`: a row for each, the message a run of
/// context answered above it, and a line where a new context window starts.
fn log_table(store: &Store, st: &SessionStats, shown: &[&Entry], page: usize) -> Res {
    let from = (page - 1) * LOG_PAGE;
    let (missed_pulls, missed_changes) = missed(st);
    // The inactive ones too: an entry may be of a rule turned off since.
    let rules: BTreeMap<i64, Rule> = store
        .list_rules(true)?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    let mut titles: BTreeMap<i64, String> = BTreeMap::new();
    let heads = [
        th(t("When")),
        th(t("How")),
        th(t("What")),
        th(t("Signals")),
        th_num(t("Score")),
        th_num(t("Tokens")),
        th(t("Outcome")),
    ];
    let mut rows = String::new();
    let line = |class: &str, said: &str| {
        format!("<tr class=\"{class}\"><td colspan=\"7\">{said}</td></tr>")
    };
    let mut epoch = epoch_at(shown, from);
    let mut message: Option<&str> = None;
    // Right after the message hook's call, which shows the message.
    let mut after_message = false;
    for e in shown.iter().skip(from).take(LOG_PAGE) {
        match e {
            Entry::Call(call) => {
                after_message = is_message(call);
                rows.push_str(&call_row(call));
            }
            Entry::Change(ch) => {
                rows.push_str(&change_row(ch, missed_changes.contains(&ch.event.id)));
            }
            Entry::Context(j) => {
                // The message a run of prompt entries answered, once above
                // them, unless its hook's call just showed it.
                let m = j.message.as_deref();
                let shown_above = after_message && j.via.as_deref() == Some(MESSAGE_HOOK);
                if let Some(text) = m.filter(|_| m != message && !shown_above) {
                    let said = format!("{}: <q>{}</q>", t("Message"), esc(text));
                    rows.push_str(&line("message", &said));
                }
                message = m;
                if j.epoch != epoch {
                    epoch = j.epoch;
                    let said = tf(
                        "Context window {}: the conversation was compacted, everything may \
                         come again",
                        &[&epoch],
                    );
                    rows.push_str(&line("reset", &said));
                }
                rows.push_str(&context_row(
                    store,
                    j,
                    st,
                    &missed_pulls,
                    &rules,
                    &mut titles,
                ));
            }
        }
    }
    Ok(table("context log", &heads, &rows))
}

/// What the agent went for without being given it, the first time, whatever
/// page shows it: the entry the metrics count as the miss (#428), the main
/// conversation's first pull of the item in full or its first change of it,
/// whichever came first by the order the metrics go by (#441), which is not
/// always the log's (by time first). A subagent's pull or change and a title
/// line are no miss. The pulls by their entry of context, then the changes by
/// their event.
fn missed(st: &SessionStats) -> (BTreeSet<i64>, BTreeSet<i64>) {
    let mut pulls = BTreeSet::new();
    let mut changes = BTreeSet::new();
    for entry in st.miss_entries.values() {
        match *entry {
            MissEntry::Pull(j) => pulls.insert(j),
            MissEntry::Change(event) => changes.insert(event),
        };
    }
    (pulls, changes)
}

/// The context window the entries are in at `from`: that of the last entry of
/// context before it, or of the first one there is.
fn epoch_at(shown: &[&Entry], from: usize) -> i64 {
    let epoch = |e: &&Entry| match e {
        Entry::Context(j) => Some(j.epoch),
        _ => None,
    };
    shown[..from]
        .iter()
        .rev()
        .find_map(epoch)
        .or_else(|| shown.iter().find_map(epoch))
        .unwrap_or_default()
}

/// Whether a call is a message's hook, which has the message as arguments.
fn is_message(call: &Call) -> bool {
    call.via == CallVia::Hook && call.name == MESSAGE_HOOK
}

/// A call's row in the session's log. The message hook's shows the
/// message, as the line above what it brought.
fn call_row(call: &Call) -> String {
    let when = esc(&render::time(&call.at));
    let mut what = String::new();
    if is_message(call) {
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
            "<tr class=\"message call\"><td class=\"when\">{when}</td><td>{MESSAGE_HOOK}</td>\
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
    let target = match e.target() {
        Some(EventTarget::Item(id)) => item_link(id),
        Some(EventTarget::Link { .. }) => {
            format!("{} {}", t("link"), object.as_deref().unwrap_or_default())
        }
        Some(EventTarget::Ref { item, .. } | EventTarget::Tag { item, .. }) => {
            format!("{} {}", item_link(item), esc(&e.target_type))
        }
        None => other_target(e),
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
         <td>{target} <span class=\"muted\">{}</span> {}</td>\
         <td></td><td></td><td></td><td>{outcome}</td></tr>",
        esc(&render::time(&e.at)),
        whose(how, ch.agent.as_deref()),
        event_action(e),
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

/// What a change of something else than an item is about. A review round's
/// writes (#431): the round has a page; a batch and a candidate are named as
/// the round's commands name them. Any other is shown as it is written,
/// masked: a reference or a topic nomd does not read still holds its value
/// (#498), masked apart from the number and kind before it.
fn other_target(e: &Event) -> String {
    let id = esc(&e.target_id);
    match e.target_type.as_str() {
        "rule" => tf("rule R{}", &[&id]),
        "round" => format!(
            "<a href=\"/round/{id}\">{}</a>",
            tf("review round {}", &[&id])
        ),
        "round_batch" => tf("batch B{}", &[&id]),
        "round_candidate" => tf("candidate C{}", &[&id]),
        "session" => session_link(id),
        other => format!(
            "{} {}",
            esc(other),
            esc(&render::masked_target(other, &e.target_id))
        ),
    }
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
        "item" => item_link(id),
        "rule" => tf("rule R{}", &[&id]),
        "session" => tf("handoff of {}", &[&session_link(id)]),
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
        ("prompt", _) => MESSAGE_HOOK,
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

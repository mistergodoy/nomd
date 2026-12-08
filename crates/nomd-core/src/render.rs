//! Plain-text rendering shared by the CLI and the MCP server, so humans and
//! agents read exactly the same thing. Compact on purpose: every line an
//! agent reads costs context.

use std::fmt::Write as _;
use std::sync::OnceLock;

use crate::model::{Item, ItemDetail, Rule, Session, Waiting};

static TIME_FORMAT: OnceLock<fn(&str) -> String> = OnceLock::new();

/// How timestamps are shown. Stored times are UTC (`2026-12-05T21:04:00Z`)
/// and shown as stored unless a formatter is set: the CLI sets one for
/// local time; the MCP server keeps UTC. Set once per process.
pub fn set_time_format(f: fn(&str) -> String) {
    let _ = TIME_FORMAT.set(f);
}

/// A stored timestamp, as this process shows it.
pub fn time(t: &str) -> String {
    TIME_FORMAT.get().map_or_else(|| t.to_owned(), |f| f(t))
}

/// One line per item: `#12   P1 task     in_progress Title  [claimed by x]`.
pub fn item_line(i: &Item) -> String {
    let mut line = format!(
        "#{:<4} P{} {:<8} {:<11} {}",
        i.id, i.priority, i.kind, i.status, i.title
    );
    if let Some(r) = &i.blocked_reason {
        let _ = write!(line, "  (waiting: {r})");
    }
    if let Some(c) = &i.claimed_by {
        let _ = write!(line, "  [claimed by {c}]");
    }
    if i.archived {
        line.push_str("  [archived]");
    }
    line
}

/// What an item waits on, for a title line: `waits on #3, #4; open child #9`.
pub fn waits_on(w: &Waiting) -> String {
    let ids = |v: &[i64]| {
        v.iter()
            .map(|i| format!("#{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut parts = Vec::new();
    if !w.blockers.is_empty() {
        parts.push(format!("waits on {}", ids(&w.blockers)));
    }
    match w.children.len() {
        0 => {}
        1 => parts.push(format!("open child {}", ids(&w.children))),
        _ => parts.push(format!("open children {}", ids(&w.children))),
    }
    parts.join("; ")
}

/// One line for the items waiting on another item, after the to-do list:
/// `waiting on another item: #111 (waits on #109, #110), #113 (waits on #112)`.
/// Empty when there are none.
pub fn waiting_line(waiting: &[Waiting]) -> String {
    if waiting.is_empty() {
        return String::new();
    }
    let list: Vec<String> = waiting
        .iter()
        .map(|w| format!("#{} ({})", w.item.id, waits_on(w)))
        .collect();
    format!("waiting on another item: {}\n", list.join(", "))
}

pub fn item_list(items: &[Item]) -> String {
    if items.is_empty() {
        return "(nothing)\n".to_owned();
    }
    items.iter().map(|i| item_line(i) + "\n").collect()
}

/// Longest value of a field change the history shows, unless asked for
/// the full history: an edited body would otherwise come twice, before and
/// after, at every edit (#118).
pub const HISTORY_VALUE_MAX: usize = 160;

/// How much of an item's history [`detail_with`] shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum History {
    /// Not shown: one line says how many changes there are and how to ask
    /// for them. The default of `show`: most reads want the item, not how
    /// it got there.
    Hidden,
    /// Every change, long values cut at [`HISTORY_VALUE_MAX`].
    Cut,
    /// Every change, every value whole.
    Full,
}

impl History {
    /// From the two switches of `show`: `full` implies the history.
    pub fn from_flags(history: bool, full: bool) -> Self {
        match (history, full) {
            (_, true) => History::Full,
            (true, false) => History::Cut,
            (false, false) => History::Hidden,
        }
    }
}

/// The whole item, without its history.
pub fn detail(d: &ItemDetail) -> String {
    detail_with(d, History::Hidden)
}

/// The whole item, with as much of its history as asked. Each change says
/// when (UTC, or local time in the CLI), on which branch and by which
/// session (`s12`).
pub fn detail_with(d: &ItemDetail, history: History) -> String {
    let i = &d.item;
    let mut out = String::new();
    let _ = writeln!(out, "#{} {}", i.id, i.title);
    let _ = writeln!(
        out,
        "kind: {}   status: {}   priority: P{}",
        i.kind, i.status, i.priority
    );
    if let Some(r) = &i.blocked_reason {
        let _ = writeln!(out, "waiting on: {r}");
    }
    if let Some(p) = i.parent_id {
        let _ = writeln!(out, "parent: #{p}");
    }
    if let Some(c) = &i.claimed_by {
        let since = i.claimed_at.as_deref().map_or_else(|| "?".to_owned(), time);
        let _ = writeln!(out, "claimed by: {c} since {since}");
    }
    if let Some(b) = &i.origin_branch {
        let _ = writeln!(out, "created on branch: {b}");
    }
    if i.permanent {
        let _ = writeln!(out, "permanent: kept if its branch is discarded");
    }
    let _ = writeln!(
        out,
        "created: {}   updated: {}",
        time(&i.created_at),
        time(&i.updated_at)
    );
    if let Some(c) = &i.closed_at {
        let archived = if i.archived { " (archived)" } else { "" };
        let _ = writeln!(out, "closed: {}{archived}", time(c));
    }
    if !d.tags.is_empty() {
        let _ = writeln!(out, "tags: {}", d.tags.join(", "));
    }
    if let Some(body) = &i.body {
        let _ = writeln!(out, "\n{body}");
    }
    if !d.children.is_empty() {
        let _ = writeln!(out, "\nchildren:");
        for c in &d.children {
            let _ = writeln!(out, "  {}", item_line(c));
        }
    }
    if !d.links.is_empty() {
        let _ = writeln!(out, "\nlinks:");
        for l in &d.links {
            let (a, b) = if l.outgoing {
                ("this".to_owned(), format!("#{}", l.other_id))
            } else {
                (format!("#{}", l.other_id), "this".to_owned())
            };
            let _ = writeln!(
                out,
                "  {a} {} {b}: {} ({})",
                l.kind, l.other_title, l.other_status
            );
        }
    }
    if !d.refs.is_empty() {
        let _ = writeln!(out, "\nreferences:");
        for (k, v) in &d.refs {
            let _ = writeln!(out, "  {k}: {v}");
        }
    }
    if history == History::Hidden {
        let _ = writeln!(
            out,
            "\nhistory: {} change(s), not shown (ask show for the history to see them)",
            d.events.len()
        );
        return out;
    }
    let _ = writeln!(out, "\nhistory:");
    let mut cut = false;
    for e in &d.events {
        let mut value = |v: Option<&str>| {
            let v = v.unwrap_or("-");
            match v.char_indices().nth(HISTORY_VALUE_MAX) {
                Some((end, _)) if history == History::Cut => {
                    cut = true;
                    format!(
                        "{}… ({} characters)",
                        v[..end].replace('\n', " "),
                        v.chars().count()
                    )
                }
                _ => v.to_owned(),
            }
        };
        let what = match (&e.field, e.target_type.as_str()) {
            (Some(f), _) => {
                let old = value(e.old_value.as_deref());
                let new = value(e.new_value.as_deref());
                format!("{f}: {old} -> {new}")
            }
            (None, "item") => e.action.clone(),
            (None, t) => format!("{} {t} {}", e.action, e.target_id),
        };
        let branch = e
            .branch
            .as_deref()
            .map(|b| format!(" [{b}]"))
            .unwrap_or_default();
        let session = e.session_id.map(|s| format!(" s{s}")).unwrap_or_default();
        let _ = writeln!(out, "  {}{branch}{session}  {what}", time(&e.at));
    }
    if cut {
        let _ = writeln!(
            out,
            "  (values over {HISTORY_VALUE_MAX} characters cut: ask for the full history to see them whole)"
        );
    }
    out
}

pub fn rule_line(r: &Rule) -> String {
    let mut flags = Vec::new();
    if r.always {
        flags.push("always");
    }
    if !r.active {
        flags.push("inactive");
    }
    let flags = if flags.is_empty() {
        String::new()
    } else {
        format!(" [{}]", flags.join(", "))
    };
    format!("R{} ({}){flags}: {}", r.id, r.scope, r.text)
}

pub fn rule_list(rules: &[Rule]) -> String {
    if rules.is_empty() {
        return "(no rules)\n".to_owned();
    }
    rules.iter().map(|r| rule_line(r) + "\n").collect()
}

/// The handoff left by a session: summary and next step.
pub fn handoff(s: &Session) -> String {
    handoff_aged(s, None)
}

/// The handoff with how long ago the session started (`2 days`), when
/// known (#119): `session 20 (2026-12-07T22:59:24Z, 2 days ago on main)`.
pub fn handoff_aged(s: &Session, age: Option<&str>) -> String {
    let mut out = String::new();
    let age = age.map(|a| format!(", {a} ago")).unwrap_or_default();
    let branch = s
        .branch
        .as_deref()
        .map(|b| format!(" on {b}"))
        .unwrap_or_default();
    let _ = writeln!(
        out,
        "session {} ({}{age}{branch}{})",
        s.id,
        time(&s.started_at),
        handoff_source(s)
            .map(|w| format!(", {w}"))
            .unwrap_or_default()
    );
    if let Some(summary) = &s.summary {
        let _ = writeln!(out, "done: {summary}");
    }
    if let Some(next) = &s.next_step {
        let _ = writeln!(out, "next: {next}");
    }
    out
}

/// Who wrote a handoff nomd made: `None` when the agent recorded it.
pub fn handoff_source(s: &Session) -> Option<&'static str> {
    match s.handoff_source.as_deref() {
        Some("draft") => Some("automatic: ended without a handoff, from nomd's draft"),
        Some("model") => Some("automatic: ended without a handoff, summarized from the transcript"),
        _ => None,
    }
}

/// One line for a session still open (another one, in parallel or dead).
pub fn open_session(s: &Session, d: &crate::draft::Draft) -> String {
    let branch = s
        .branch
        .as_deref()
        .map(|b| format!(" on {b}"))
        .unwrap_or_default();
    let seen = s.activity_at.as_deref().unwrap_or(&s.started_at);
    format!(
        "session {} open{branch}, last seen {}: {}",
        s.id,
        time(seen),
        d.line()
    )
}

/// The topic list with the version `create_topic` asks for.
pub fn topic_list(version: i64, topics: &[crate::topics::Topic]) -> String {
    let mut out = format!("topics_version: {version} (pass it as seen_version to create_topic)\n");
    if topics.is_empty() {
        out.push_str("(no topics)\n");
    }
    for t in topics {
        let _ = write!(out, "{}: {}", t.name, t.description);
        if !t.aliases.is_empty() {
            let _ = write!(out, " (also: {})", t.aliases.join(", "));
        }
        if !t.counts.is_empty() {
            let counts: Vec<String> = t.counts.iter().map(|(s, n)| format!("{s} {n}")).collect();
            let _ = write!(out, " [{}]", counts.join(", "));
        }
        out.push('\n');
    }
    out
}

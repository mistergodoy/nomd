//! Plain-text rendering shared by the CLI and the MCP server, so humans and
//! agents read exactly the same thing. Compact on purpose: every line an
//! agent reads costs context.

use std::fmt::Write as _;

use crate::model::{Item, ItemDetail, Rule, Session};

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

pub fn item_list(items: &[Item]) -> String {
    if items.is_empty() {
        return "(nothing)\n".to_owned();
    }
    items.iter().map(|i| item_line(i) + "\n").collect()
}

pub fn detail(d: &ItemDetail) -> String {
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
        let since = i.claimed_at.as_deref().unwrap_or("?");
        let _ = writeln!(out, "claimed by: {c} since {since}");
    }
    if let Some(b) = &i.origin_branch {
        let _ = writeln!(out, "created on branch: {b}");
    }
    if i.permanent {
        let _ = writeln!(out, "permanent: kept if its branch is discarded");
    }
    let _ = writeln!(out, "created: {}   updated: {}", i.created_at, i.updated_at);
    if let Some(c) = &i.closed_at {
        let archived = if i.archived { " (archived)" } else { "" };
        let _ = writeln!(out, "closed: {c}{archived}");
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
    let _ = writeln!(out, "\nhistory:");
    for e in &d.events {
        let what = match (&e.field, e.target_type.as_str()) {
            (Some(f), _) => format!(
                "{f}: {} -> {}",
                e.old_value.as_deref().unwrap_or("-"),
                e.new_value.as_deref().unwrap_or("-")
            ),
            (None, "item") => e.action.clone(),
            (None, t) => format!("{} {t} {}", e.action, e.target_id),
        };
        let branch = e
            .branch
            .as_deref()
            .map(|b| format!(" [{b}]"))
            .unwrap_or_default();
        let _ = writeln!(out, "  {}{branch}  {what}", e.at);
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
    let mut out = String::new();
    let branch = s
        .branch
        .as_deref()
        .map(|b| format!(" on {b}"))
        .unwrap_or_default();
    let _ = writeln!(out, "session {} ({}{branch})", s.id, s.started_at);
    if let Some(summary) = &s.summary {
        let _ = writeln!(out, "done: {summary}");
    }
    if let Some(next) = &s.next_step {
        let _ = writeln!(out, "next: {next}");
    }
    out
}

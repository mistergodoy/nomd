//! `nomd export`: the whole database as deterministic text, for reading
//! and for reviewing changes in git, since the database itself stays out of
//! it: the brief, the objective (#668), the rules with what brings them
//! (triggers), the topics
//! with their descriptions, distinctions and aliases, the items with their
//! due dates, links, references, tags and resolution, the handoffs and the
//! branches. The same database always gives the same text: ordered by id
//! (topics by name), and without what changes on its own (`updated_at`,
//! claims, telemetry), the change history (`show --history`), the
//! archive of imported markdown files and the review rounds (`rounds`):
//! their candidates are not the project's memory until promoted, and what
//! was promoted is here as the items it became. It is never read back.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::model::{Item, LinkKind, RefKind, Status};
use crate::render::{every, note_label, resolution_label};
use crate::store::{ITEM_COLUMNS, SESSION_COLUMNS, choice_line, item_from_row, session_from_row};
use crate::{Result, Store, db};

/// Markdown-ish text; an indented body keeps its line breaks.
pub fn export(store: &Store) -> Result<String> {
    let mut out = String::from("# nomd export\n");
    if let Some(base) = store.base_branch() {
        let _ = writeln!(out, "\nbase branch: {base}");
    }
    let texts = [
        ("Project brief", store.brief()?),
        ("Project objective", store.objective()?),
    ];
    for (heading, text) in texts {
        if let Some(text) = text {
            let _ = writeln!(out, "\n## {heading}\n\n{text}");
        }
    }
    rules(&mut out, store)?;
    topics(&mut out, store)?;
    items(&mut out, store)?;
    handoffs(&mut out, store)?;
    branches(&mut out, store)?;
    Ok(out)
}

fn rules(out: &mut String, store: &Store) -> Result<()> {
    out.push_str("\n## Rules\n\n");
    let mut rules = store.list_rules(true)?;
    rules.sort_by_key(|r| r.id);
    if rules.is_empty() {
        out.push_str("(none)\n");
    }
    for r in &rules {
        let mut flags = vec![r.scope.clone()];
        if r.always {
            flags.push("always".into());
        }
        if !r.active {
            flags.push("inactive".into());
        }
        if let Some(b) = &r.origin_branch {
            flags.push(format!("branch {b}"));
        }
        let _ = writeln!(out, "- R{} [{}] {}", r.id, flags.join(", "), r.text);
        // In the order stored, as `rule ls` lists them (#247).
        if !r.triggers.is_empty() {
            let t: Vec<String> = r.triggers.iter().map(ToString::to_string).collect();
            let _ = writeln!(out, "    comes with: {}", t.join(", "));
        }
    }
    Ok(())
}

/// The vocabulary of tags (#247).
fn topics(out: &mut String, store: &Store) -> Result<()> {
    out.push_str("\n## Topics\n");
    let aliases: BTreeMap<String, Vec<String>> = grouped(db::rows(
        store.connection(),
        "SELECT topic, alias FROM topic_aliases ORDER BY topic, alias",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?);
    let topics: Vec<(String, String, Option<String>)> = db::rows(
        store.connection(),
        "SELECT name, description, distinctions FROM topics ORDER BY name",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if topics.is_empty() {
        out.push_str("\n(none)\n");
    }
    for (name, description, distinctions) in &topics {
        let _ = writeln!(out, "\n### {name}");
        if let Some(a) = aliases.get(name) {
            let _ = writeln!(out, "aliases: {}", a.join(", "));
        }
        out.push('\n');
        indented(out, description);
        if let Some(d) = distinctions {
            out.push('\n');
            indented(out, &format!("distinct from:\n{d}"));
        }
    }
    Ok(())
}

/// The items, with their tags, references and links.
fn items(out: &mut String, store: &Store) -> Result<()> {
    let conn = store.connection();
    let links: BTreeMap<i64, Vec<(LinkKind, i64)>> = grouped(db::rows(
        conn,
        "SELECT src_id, kind, dst_id FROM links ORDER BY src_id, kind, dst_id",
        [],
        |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))),
    )?);
    let refs: BTreeMap<i64, Vec<(RefKind, String)>> = grouped(db::rows(
        conn,
        "SELECT item_id, kind, value FROM refs ORDER BY item_id, kind, value",
        [],
        |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))),
    )?);
    let tags = store.tags_by_item()?;

    out.push_str("\n## Items\n");
    let items: Vec<Item> = db::rows(
        conn,
        &format!("SELECT {ITEM_COLUMNS} FROM items i ORDER BY i.id"),
        [],
        item_from_row,
    )?;
    if items.is_empty() {
        out.push_str("\n(none)\n");
    }
    for i in &items {
        let _ = writeln!(
            out,
            "\n### #{} {} — {} {} P{}\n{}",
            i.id,
            i.title,
            i.kind,
            i.status,
            i.priority,
            facts(i).join(" · ")
        );
        if let Some(t) = tags.get(&i.id) {
            let _ = writeln!(out, "tags: {}", t.join(", "));
        }
        if let Some(r) = refs.get(&i.id) {
            let r: Vec<String> = r.iter().map(|(k, v)| format!("{k}:{v}")).collect();
            let _ = writeln!(out, "refs: {}", r.join(", "));
        }
        if let Some(l) = links.get(&i.id) {
            let l: Vec<String> = l.iter().map(|(k, d)| format!("{k} #{d}")).collect();
            let _ = writeln!(out, "links: {}", l.join(", "));
        }
        if let Some(body) = &i.body {
            out.push('\n');
            indented(out, body);
        }
        if let Some(r) = &i.resolution {
            out.push('\n');
            indented(out, &format!("{}{r}", resolution_label(i)));
        }
    }
    Ok(())
}

/// What an item's fields say of it, besides its texts.
fn facts(i: &Item) -> Vec<String> {
    let mut facts = Vec::new();
    if let Some(r) = &i.blocked_reason {
        if i.status == Status::AwaitingOwner {
            let choices: Vec<String> = i
                .choices
                .iter()
                .enumerate()
                .map(|(n, c)| choice_line(n, c))
                .collect();
            facts.push(format!("asks the owner: {r} ({})", choices.join("; ")));
        } else {
            facts.push(format!("waiting on: {r}"));
        }
    }
    if let Some(n) = &i.review_note {
        facts.push(format!("{}: {n}", note_label(i)));
    }
    // As `show` writes it (#247). A period without a date is refused since
    // v18; one left from before still shows.
    match (&i.due, i.every) {
        (Some(d), e) => facts.push(format!("due: {d}{}", every(e))),
        (None, Some(_)) => facts.push(format!("due: none{}", every(i.every))),
        (None, None) => {}
    }
    if let Some(p) = i.parent_id {
        facts.push(format!("parent: #{p}"));
    }
    if let Some(b) = &i.origin_branch {
        facts.push(format!("branch: {b}"));
    }
    if i.permanent {
        facts.push("permanent".into());
    }
    if i.archived {
        facts.push("archived".into());
    }
    facts.push(format!("created: {}", i.created_at));
    if let Some(c) = &i.closed_at {
        facts.push(format!("closed: {c}"));
    }
    facts
}

/// The sessions that recorded a handoff.
fn handoffs(out: &mut String, store: &Store) -> Result<()> {
    out.push_str("\n## Sessions\n");
    let sessions = db::rows(
        store.connection(),
        &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE summary IS NOT NULL ORDER BY id"),
        [],
        session_from_row,
    )?;
    if sessions.is_empty() {
        out.push_str("\n(none)\n");
    }
    for s in &sessions {
        let _ = write!(out, "\n### Session {} — {}", s.id, s.started_at);
        if let Some(e) = &s.ended_at {
            let _ = write!(out, " to {e}");
        }
        if let Some(b) = &s.branch {
            let _ = write!(out, " · {b}");
        }
        if let Some(c) = &s.commit_hash {
            let _ = write!(out, " · {}", &c[..c.len().min(10)]);
        }
        out.push('\n');
        if let Some(src) = &s.handoff_source {
            let _ = writeln!(out, "automatic handoff ({src})");
        }
        if let Some(summary) = &s.summary {
            let _ = writeln!(out, "done: {summary}");
        }
        if let Some(n) = &s.next_step {
            let _ = writeln!(out, "next: {n}");
        }
        match (&s.taken_over_at, s.taken_over_by) {
            (Some(at), Some(by)) => {
                let _ = writeln!(out, "taken over by session {by} ({at})");
            }
            (Some(at), None) => {
                let _ = writeln!(out, "closed ({at})");
            }
            _ => out.push_str("pending\n"),
        }
    }
    Ok(())
}

fn branches(out: &mut String, store: &Store) -> Result<()> {
    let mut branches = store.list_branches()?;
    if branches.is_empty() {
        return Ok(());
    }
    out.push_str("\n## Branches\n\n");
    branches.sort_by(|a, b| a.name.cmp(&b.name));
    for b in branches {
        let when = b.resolved_at.map(|r| format!(" ({r})")).unwrap_or_default();
        let _ = writeln!(out, "- {}: {}{when}", b.name, b.state);
    }
    Ok(())
}

/// The rows of each key, in their order.
fn grouped<K: Ord, V>(rows: Vec<(K, V)>) -> BTreeMap<K, Vec<V>> {
    let mut groups: BTreeMap<K, Vec<V>> = BTreeMap::new();
    for (key, row) in rows {
        groups.entry(key).or_default().push(row);
    }
    groups
}

/// Each line of `text` under a 4-space indent: it keeps its line breaks.
fn indented(out: &mut String, text: &str) {
    for line in text.lines() {
        let _ = writeln!(out, "    {line}");
    }
}

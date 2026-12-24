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

use rusqlite::params;

use crate::model::{Item, LinkKind, RefKind};
use crate::store::{ITEM_COLUMNS, item_from_row};
use crate::{Result, Store};

/// Markdown-ish text; an indented body keeps its line breaks.
pub fn export(store: &Store) -> Result<String> {
    let conn = store.connection();
    let mut out = String::from("# nomd export\n");
    if let Some(base) = store.base_branch() {
        let _ = writeln!(out, "\nbase branch: {base}");
    }

    // ---- brief
    if let Some(brief) = store.brief()? {
        out.push_str("\n## Project brief\n\n");
        out.push_str(&brief);
        out.push('\n');
    }
    if let Some(objective) = store.objective()? {
        out.push_str("\n## Project objective\n\n");
        out.push_str(&objective);
        out.push('\n');
    }

    // ---- rules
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

    // ---- topics: the vocabulary of tags (#247)
    out.push_str("\n## Topics\n");
    let mut aliases: BTreeMap<String, Vec<String>> = BTreeMap::new();
    {
        let mut stmt =
            conn.prepare("SELECT topic, alias FROM topic_aliases ORDER BY topic, alias")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for row in rows {
            let (topic, alias): (String, String) = row?;
            aliases.entry(topic).or_default().push(alias);
        }
    }
    let topics = conn
        .prepare("SELECT name, description, distinctions FROM topics ORDER BY name")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if topics.is_empty() {
        out.push_str("\n(none)\n");
    }
    for (name, description, distinctions) in &topics {
        let _ = writeln!(out, "\n### {name}");
        if let Some(a) = aliases.get(name) {
            let _ = writeln!(out, "aliases: {}", a.join(", "));
        }
        out.push('\n');
        indented(&mut out, description);
        if let Some(d) = distinctions {
            out.push('\n');
            indented(&mut out, &format!("distinct from:\n{d}"));
        }
    }

    // ---- items, with their links, references and tags
    let mut links: BTreeMap<i64, Vec<(LinkKind, i64)>> = BTreeMap::new();
    {
        let mut stmt =
            conn.prepare("SELECT src_id, kind, dst_id FROM links ORDER BY src_id, kind, dst_id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        for row in rows {
            let (src, kind, dst): (i64, LinkKind, i64) = row?;
            links.entry(src).or_default().push((kind, dst));
        }
    }
    let mut refs: BTreeMap<i64, Vec<(RefKind, String)>> = BTreeMap::new();
    {
        let mut stmt =
            conn.prepare("SELECT item_id, kind, value FROM refs ORDER BY item_id, kind, value")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        for row in rows {
            let (id, kind, value): (i64, RefKind, String) = row?;
            refs.entry(id).or_default().push((kind, value));
        }
    }
    let tags = store.tags_by_item()?;

    out.push_str("\n## Items\n");
    let items: Vec<Item> = conn
        .prepare(&format!("SELECT {ITEM_COLUMNS} FROM items i ORDER BY i.id"))?
        .query_map(params![], item_from_row)?
        .collect::<rusqlite::Result<_>>()?;
    if items.is_empty() {
        out.push_str("\n(none)\n");
    }
    for i in &items {
        let _ = writeln!(
            out,
            "\n### #{} {} — {} {} P{}",
            i.id, i.title, i.kind, i.status, i.priority
        );
        let mut meta = Vec::new();
        if let Some(r) = &i.blocked_reason {
            if i.status == crate::model::Status::AwaitingOwner {
                let choices: Vec<String> = i
                    .choices
                    .iter()
                    .enumerate()
                    .map(|(n, c)| crate::store::choice_line(n, c))
                    .collect();
                meta.push(format!("asks the owner: {r} ({})", choices.join("; ")));
            } else {
                meta.push(format!("waiting on: {r}"));
            }
        }
        if let Some(n) = &i.review_note {
            meta.push(format!("{}: {n}", crate::render::note_label(i)));
        }
        // As `show` writes it (#247). A period without a date is refused
        // since v18; one left from before still shows.
        match (&i.due, i.every) {
            (Some(d), e) => meta.push(format!("due: {d}{}", crate::render::every(e))),
            (None, Some(_)) => meta.push(format!("due: none{}", crate::render::every(i.every))),
            (None, None) => {}
        }
        if let Some(p) = i.parent_id {
            meta.push(format!("parent: #{p}"));
        }
        if let Some(b) = &i.origin_branch {
            meta.push(format!("branch: {b}"));
        }
        if i.permanent {
            meta.push("permanent".into());
        }
        if i.archived {
            meta.push("archived".into());
        }
        meta.push(format!("created: {}", i.created_at));
        if let Some(c) = &i.closed_at {
            meta.push(format!("closed: {c}"));
        }
        let _ = writeln!(out, "{}", meta.join(" · "));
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
            indented(&mut out, body);
        }
        if let Some(r) = &i.resolution {
            out.push('\n');
            indented(
                &mut out,
                &format!("{}{r}", crate::render::resolution_label(i)),
            );
        }
    }

    // ---- handoffs
    out.push_str("\n## Sessions\n");
    let mut stmt = conn.prepare(
        "SELECT id, started_at, ended_at, branch, commit_hash, summary, next_step,
                taken_over_at, taken_over_by, handoff_source
           FROM sessions WHERE summary IS NOT NULL ORDER BY id",
    )?;
    let sessions = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<i64>>(8)?,
                r.get::<_, Option<String>>(9)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if sessions.is_empty() {
        out.push_str("\n(none)\n");
    }
    for (id, started, ended, branch, commit, summary, next, taken_at, taken_by, source) in sessions
    {
        let mut head = format!("\n### Session {id} — {started}");
        if let Some(e) = ended {
            let _ = write!(head, " to {e}");
        }
        if let Some(b) = branch {
            let _ = write!(head, " · {b}");
        }
        if let Some(c) = commit {
            let _ = write!(head, " · {}", &c[..c.len().min(10)]);
        }
        let _ = writeln!(out, "{head}");
        if let Some(src) = source {
            let _ = writeln!(out, "automatic handoff ({src})");
        }
        let _ = writeln!(out, "done: {summary}");
        if let Some(n) = next {
            let _ = writeln!(out, "next: {n}");
        }
        match (taken_at, taken_by) {
            (Some(at), Some(by)) => {
                let _ = writeln!(out, "taken over by session {by} ({at})");
            }
            (Some(at), None) => {
                let _ = writeln!(out, "closed ({at})");
            }
            _ => out.push_str("pending\n"),
        }
    }

    // ---- branches
    let mut branches = store.list_branches()?;
    if !branches.is_empty() {
        out.push_str("\n## Branches\n\n");
        branches.sort_by(|a, b| a.name.cmp(&b.name));
        for b in branches {
            let when = b.resolved_at.map(|r| format!(" ({r})")).unwrap_or_default();
            let _ = writeln!(out, "- {}: {}{when}", b.name, b.state);
        }
    }
    Ok(out)
}

/// Each line of `text` under a 4-space indent: it keeps its line breaks.
fn indented(out: &mut String, text: &str) {
    for line in text.lines() {
        let _ = writeln!(out, "    {line}");
    }
}

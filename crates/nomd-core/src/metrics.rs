//! Context metrics (docs/DESIGN.md §9, "Medição"), from `injections` and
//! `events`, per session:
//!
//! - **hit**: an item injected (at start or by a prompt) that the session
//!   then changed;
//! - **read**: injected, not changed, but pulled with `show`;
//! - **noise**: injected and never touched;
//! - **miss**: an item the session pulled or changed without having been
//!   given it first (it had to look for it). Items the session created are
//!   not misses.
//!
//! Only start/prompt injections of items count; the index lines of ready
//! items at start are not recorded, so they are neither hits nor noise.
//!
//! Each given item is also counted under every [`Signal`] of the injection
//! that first brought it (`None`: recorded before signals were), so one
//! item with two signals counts under both.

use std::collections::{BTreeMap, BTreeSet};

use crate::context::Signal;
use crate::{Result, Store};

/// What became of the items one signal brought.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Outcome {
    pub given: i64,
    pub hits: i64,
    pub read: i64,
    pub noise: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub session_id: i64,
    pub started_at: String,
    pub branch: Option<String>,
    /// Tokens injected at start and by prompts (rules, handoff, items).
    pub start_tokens: i64,
    pub prompt_tokens: i64,
    pub prompts_with_context: i64,
    pub rules: i64,
    /// Distinct items injected.
    pub injected: i64,
    pub hits: i64,
    pub read: i64,
    pub noise: i64,
    pub misses: i64,
    /// Given items by signal.
    pub by_signal: BTreeMap<Option<Signal>, Outcome>,
}

impl SessionStats {
    pub fn tokens(&self) -> i64 {
        self.start_tokens + self.prompt_tokens
    }
}

impl Store {
    /// Stats of the `limit` most recent sessions that got any injection or
    /// wrote anything, newest first.
    pub fn session_stats(&self, limit: usize) -> Result<Vec<SessionStats>> {
        let conn = self.connection();
        let sessions: Vec<(i64, String, Option<String>)> = conn
            .prepare(
                "SELECT s.id, s.started_at, s.branch FROM sessions s
                  WHERE EXISTS (SELECT 1 FROM injections j WHERE j.session_id = s.id)
                     OR EXISTS (SELECT 1 FROM events e WHERE e.session_id = s.id)
                  ORDER BY s.id DESC LIMIT ?1",
            )?
            .query_map([limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;

        let mut out = Vec::new();
        for (sid, started_at, branch) in sessions {
            let mut s = SessionStats {
                session_id: sid,
                started_at,
                branch,
                ..SessionStats::default()
            };
            // Tokens and counts by origin.
            let mut stmt = conn.prepare(
                "SELECT origin, target_type, target_id, coalesce(tokens, 0), at, signals
                   FROM injections WHERE session_id = ?1 ORDER BY id",
            )?;
            let rows = stmt
                .query_map([sid], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            // First time each item reached the session, given vs pulled,
            // and the signals that first brought it.
            let mut given: BTreeMap<i64, String> = BTreeMap::new();
            let mut why: BTreeMap<i64, Vec<Option<Signal>>> = BTreeMap::new();
            let mut pulled: BTreeMap<i64, String> = BTreeMap::new();
            let mut prompt_times: BTreeSet<String> = BTreeSet::new();
            for (origin, kind, id, tokens, at, signals) in rows {
                match origin.as_str() {
                    "start" => s.start_tokens += tokens,
                    "prompt" => {
                        s.prompt_tokens += tokens;
                        prompt_times.insert(at.clone());
                    }
                    _ => {}
                }
                if kind == "rule" && origin != "pulled" {
                    s.rules += 1;
                }
                if kind != "item" {
                    continue;
                }
                if origin == "pulled" {
                    pulled.entry(id).or_insert(at);
                } else if let std::collections::btree_map::Entry::Vacant(slot) = given.entry(id) {
                    slot.insert(at);
                    let parsed: Vec<Option<Signal>> = signals
                        .as_deref()
                        .unwrap_or("")
                        .split(',')
                        .filter_map(Signal::parse)
                        .map(Some)
                        .collect();
                    why.insert(
                        id,
                        if parsed.is_empty() {
                            vec![None]
                        } else {
                            parsed
                        },
                    );
                }
            }
            s.prompts_with_context = prompt_times.len() as i64;

            // Items the session changed (first change), and created.
            let mut changed: BTreeMap<i64, String> = BTreeMap::new();
            let mut created: BTreeSet<i64> = BTreeSet::new();
            let mut stmt = conn.prepare(
                "SELECT target_id, action, at FROM events
                  WHERE session_id = ?1 AND target_type = 'item' ORDER BY id",
            )?;
            let rows = stmt
                .query_map([sid], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, action, at) in rows {
                let Ok(id) = id.parse::<i64>() else { continue };
                if action == "create" {
                    created.insert(id);
                }
                changed.entry(id).or_insert(at);
            }

            s.injected = given.len() as i64;
            for (id, at) in &given {
                let outcome: fn(&mut Outcome) -> &mut i64 =
                    if changed.get(id).is_some_and(|c| c >= at) {
                        s.hits += 1;
                        |o| &mut o.hits
                    } else if pulled.contains_key(id) {
                        s.read += 1;
                        |o| &mut o.read
                    } else {
                        s.noise += 1;
                        |o| &mut o.noise
                    };
                for signal in &why[id] {
                    let o = s.by_signal.entry(*signal).or_default();
                    o.given += 1;
                    *outcome(o) += 1;
                }
            }
            let looked_up: BTreeSet<i64> = pulled
                .keys()
                .chain(changed.keys())
                .copied()
                .filter(|id| !created.contains(id))
                .collect();
            for id in looked_up {
                let first_use = [pulled.get(&id), changed.get(&id)]
                    .into_iter()
                    .flatten()
                    .min()
                    .cloned()
                    .unwrap_or_default();
                if given.get(&id).is_none_or(|g| *g > first_use) {
                    s.misses += 1;
                }
            }
            out.push(s);
        }
        Ok(out)
    }
}

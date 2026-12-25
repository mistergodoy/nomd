//! The topics a worktree focuses on (#167), which its to-do list keeps to.

use rusqlite::{Connection, OptionalExtension};

use super::Store;
use crate::Result;

impl Store {
    /// The topics this worktree focuses on (#167): `todo` and the start of
    /// a session list only their items, and say how many are left out.
    /// Empty: no focus. A topic merged since reads as the one it went into
    /// (its alias now); one that no longer names a topic or alias is
    /// dropped.
    pub fn focus(&self) -> Result<Vec<String>> {
        focus_of(&self.conn, self.actor.worktree.as_deref())
    }

    /// The worktrees whose focus leaves item `id` out of the to-do list
    /// as `todo` and `start` without an id read it there (#625): each
    /// with its focus, resolved as [`Store::focus`] reads it (a topic
    /// merged since as the one it went into), when the item has none of
    /// its topics; this worktree first, as `None`, the others by their
    /// root. Empty when no focus leaves it out, which says nothing of
    /// whether it is in the list: that is the list's to say.
    pub fn focus_leaving_out(&self, id: i64) -> Result<Vec<(Option<String>, Vec<String>)>> {
        let item = vec![self.get_item(id)?];
        let here = self.actor.worktree.as_deref().unwrap_or("");
        let mut out = Vec::new();
        for (root, value) in self.focused_worktrees()? {
            let topics = focus_topics(&self.conn, &value);
            if topics.is_empty() || !self.with_topics(item.clone(), &topics, false)?.is_empty() {
                continue;
            }
            if root == here {
                out.insert(0, (None, topics));
            } else if !root.is_empty() {
                out.push((Some(root), topics));
            }
        }
        Ok(out)
    }

    /// Sets this worktree's focus to `topics` (names or aliases); none
    /// clears it. Returns the topics, resolved.
    pub fn set_focus(&mut self, topics: &[String]) -> Result<Vec<String>> {
        let mut names: Vec<String> = Vec::new();
        for t in topics {
            let name = crate::topics::resolve_tag(&self.conn, t)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let key = focus_key(self.actor.worktree.as_deref());
        let old: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [&key], |r| {
                r.get(0)
            })
            .optional()?;
        let new = (!names.is_empty()).then(|| names.join(","));
        if old == new {
            return Ok(names);
        }
        self.write(|w| {
            match &new {
                Some(v) => w.conn.execute(
                    "INSERT INTO meta(key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [&key, v],
                )?,
                None => w.conn.execute("DELETE FROM meta WHERE key = ?1", [&key])?,
            };
            let action = match (&old, &new) {
                (None, _) => "create",
                (_, None) => "delete",
                _ => "update",
            };
            w.event(
                "project",
                "focus",
                action,
                Some(&key),
                old.as_deref(),
                new.as_deref(),
            )
        })?;
        Ok(names)
    }

    /// The worktrees that have a focus (#192): (root, topics as stored).
    pub fn focused_worktrees(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT substr(key, 7), value FROM meta WHERE key LIKE 'focus:%' ORDER BY key",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Moves the focus of worktree `from` (gone) to worktree `to`, or drops
    /// it with `None` (#192). Each key change is an event, as in
    /// [`Store::set_focus`].
    pub fn move_focus(&mut self, from: &str, to: Option<&str>) -> Result<()> {
        let old_key = format!("focus:{from}");
        self.write_with(false, |w| {
            let value: Option<String> = w
                .conn
                .query_row("SELECT value FROM meta WHERE key = ?1", [&old_key], |r| {
                    r.get(0)
                })
                .optional()?;
            let Some(value) = value else {
                return Ok(());
            };
            w.conn
                .execute("DELETE FROM meta WHERE key = ?1", [&old_key])?;
            w.event(
                "project",
                "focus",
                "delete",
                Some(&old_key),
                Some(&value),
                None,
            )?;
            if let Some(to) = to {
                let new_key = format!("focus:{to}");
                w.conn.execute(
                    "INSERT INTO meta(key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO NOTHING",
                    [&new_key, &value],
                )?;
                w.event(
                    "project",
                    "focus",
                    "create",
                    Some(&new_key),
                    None,
                    Some(&value),
                )?;
            }
            Ok(())
        })
    }
}

/// The topics of a focus as stored (`value`, names or aliases separated
/// by commas), resolved, each once ([`Store::focus`]): a topic merged
/// since is an alias of the one it went into, and reads as that one; a
/// word that no longer names a topic or alias (an alias removed since) is
/// dropped.
fn focus_topics(conn: &Connection, value: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in value.split(',').filter(|t| !t.is_empty()) {
        if let Ok(name) = crate::topics::resolve_tag(conn, t)
            && !out.contains(&name)
        {
            out.push(name);
        }
    }
    out
}

/// The `meta` key of the focus of the worktree whose root is `worktree`.
fn focus_key(worktree: Option<&str>) -> String {
    format!("focus:{}", worktree.unwrap_or(""))
}

/// [`Store::focus`] on `conn`, for the worktree whose root is `worktree`.
pub(super) fn focus_of(conn: &Connection, worktree: Option<&str>) -> Result<Vec<String>> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [focus_key(worktree)],
            |r| r.get(0),
        )
        .optional()?;
    Ok(focus_topics(conn, value.as_deref().unwrap_or("")))
}

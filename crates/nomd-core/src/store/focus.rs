//! The topics a worktree focuses on (#167), which its to-do list keeps to.

use rusqlite::Connection;

use super::Store;
use super::lists::with_topics;
use crate::{Result, db};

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
            if topics.is_empty()
                || !with_topics(&self.conn, item.clone(), &topics, false)?.is_empty()
            {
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
        let old = db::meta(&self.conn, &key)?;
        let new = (!names.is_empty()).then(|| names.join(","));
        if old != new {
            self.write(|w| w.set_project("focus", &key, old.as_deref(), new.as_deref()))?;
        }
        Ok(names)
    }

    /// The worktrees that have a focus (#192): (root, topics as stored).
    pub(crate) fn focused_worktrees(&self) -> Result<Vec<(String, String)>> {
        db::rows(
            &self.conn,
            &format!(
                "SELECT substr(key, {}), value FROM meta WHERE key LIKE '{FOCUS}%' ORDER BY key",
                FOCUS.len() + 1
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }

    /// Moves the focus of worktree `from` (gone) to worktree `to`, or drops
    /// it with `None` (#192). Each key change is an event, as in
    /// [`Store::set_focus`].
    pub(crate) fn move_focus(&mut self, from: &str, to: Option<&str>) -> Result<()> {
        let old_key = focus_key(Some(from));
        self.write_with(false, |w| {
            let Some(value) = db::meta(w.conn, &old_key)? else {
                return Ok(());
            };
            w.set_project("focus", &old_key, Some(&value), None)?;
            if let Some(to) = to {
                let new_key = focus_key(Some(to));
                // Not in place of a focus the worktree already has.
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

/// What the `meta` key of a focus begins with, before the worktree's root.
const FOCUS: &str = "focus:";

/// The `meta` key of the focus of the worktree whose root is `worktree`.
fn focus_key(worktree: Option<&str>) -> String {
    format!("{FOCUS}{}", worktree.unwrap_or(""))
}

/// [`Store::focus`] on `conn`, for the worktree whose root is `worktree`.
pub(super) fn focus_of(conn: &Connection, worktree: Option<&str>) -> Result<Vec<String>> {
    let value = db::meta(conn, &focus_key(worktree))?;
    Ok(focus_topics(conn, value.as_deref().unwrap_or("")))
}

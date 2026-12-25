//! What this conversation already has, which does not come again.
//!
//! A conversation is a session's main one or one of its subagents'
//! (`Actor::agent`, `injections.agent` and `events.agent`; #146): a
//! subagent shares the session but starts with nothing, so "given" and
//! "written here" below go by session and conversation, and a change made
//! in another conversation of the session counts as a change from
//! elsewhere.
//!
//! `sessions.context_epoch` starts at 0 and advances when the conversation
//! loses what was injected (a compaction: the SessionStart hook after it
//! marks it next to every database it may work in, before it opens any,
//! and whichever process of the session opens the database first (that
//! hook, or if it fails before, another hook, the MCP server, the nomd
//! the agent runs) takes the mark and advances the epoch, once per
//! compaction, which `compactions` records, #449; not the PreCompact
//! hook, which may come long before the compaction or with none after
//! it).
//! Nothing already in `injections` for this session and epoch is injected
//! again, unless the item or rule changed since (by its events, the item's
//! tags and references included, which do not move `updated_at`) by another
//! session or outside any: a change this session made itself (an update,
//! a claim, a tag) is already in its conversation. What the agent pulled
//! with `show` counts as seen. An item the session itself created in the
//! current epoch, or a rule it created or switched on or off there, with
//! no change from another session since, is not injected into it; a later
//! compaction (`sessions.context_reset_at`) brings it back.
//!
//! "Since" goes by event id, not by time: times have one-second
//! resolution, and a change in the same second as a delivery could not be
//! told before or after it. Each delivery records the last event that
//! existed before its text was read (`injections.seen_event`, from
//! `Store::event_mark`), and each compaction the last event before it
//! (`sessions.context_reset_event`); event ids follow the commit order and
//! never tie. Rows recorded before those columns compare by time.
//!
//! An item that did change since it was given in this epoch comes as its
//! changes only (#128): the conversation still holds the old version, and
//! nothing in Claude Code removes it (#127), so sending the whole item
//! again would leave two versions in it. `render::changes` writes the
//! fields from their first old value to their last new one, the body as a
//! line diff, and the tags, files and links added or removed, from the
//! events after the last time it was given (`Store::item_given_at`). `show`
//! does the same (`Store::show_text`): an item the conversation has comes
//! as its changes, or one line saying nothing changed, unless the full
//! item or its history is asked for, or the command may be another
//! conversation's (#720, `shell_calls.rs`). So does `start` (#493), whose
//! changes then include its own claim. After a compaction or a `/clear` the
//! epoch is new, nothing counts as given, and the item comes whole.
//!
//! Every injection records the signals that brought it (`injections.signals`),
//! which feeds the hit/read/noise/miss metrics per signal (`metrics.rs`).
//! The weights here are tuned from those numbers.

use std::fmt::Write as _;

use rusqlite::{OptionalExtension, params};

use super::Piece;
use crate::model::Item;
use crate::{Result, Store, render};

/// Items listed with their state in the PreCompact instructions (#129).
const COMPACT_ITEMS_MAX: usize = 30;

/// The start of the PreCompact instructions (#129); the item lines follow.
const COMPACT_INSTRUCTIONS: &str = "\
nomd: this conversation has items of the project's nomd database (#N). \
The database keeps them whole, and nomd sends an item again after the \
compaction when it is relevant. In the summary, name each item that \
matters to the work by its number and title, with what the work needed \
from it and its current state below. Do not copy item bodies, and do not \
rebuild an item from the versions or the changes (\"changed since you got \
it\") earlier in the conversation: they may be out of date. Current state:
";

impl Store {
    /// Whether this conversation got the project brief in its current
    /// epoch: the start context put it there, or `todo` brought it, each
    /// recorded as the `project` piece. Decided by what was delivered, not
    /// by the session having been opened by the SessionStart hook (#244,
    /// #257): a start that left the brief out to stay under Claude Code's
    /// limit, or that never ran, did not give it, and `todo` brings it. A
    /// subagent's conversation starts without it.
    pub fn brief_given(&self) -> Result<bool> {
        self.text_given(Piece::Project)
    }

    /// Whether this conversation got nomd's usage guide in its current
    /// epoch: the start context opens with it (its `guide` piece), the
    /// SubagentStart hook gives a subagent its own, and `todo` brings it to
    /// a conversation whose start never came (#257). Decided by what was
    /// delivered, as [`Store::brief_given`].
    pub fn guide_given(&self) -> Result<bool> {
        self.text_given(Piece::Guide)
    }

    /// Whether this conversation got the piece of text `piece` in its
    /// current epoch (`false` without a session).
    pub fn text_given(&self, piece: Piece) -> Result<bool> {
        let Some(id) = self.actor().session_id else {
            return Ok(false);
        };
        Ok(self.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM injections
                             WHERE session_id = ?1 AND target_type = 'text' AND piece = ?2
                               AND title_only = 0 AND agent IS ?3
                               AND epoch = (SELECT context_epoch FROM sessions WHERE id = ?1))",
            params![id, piece, self.actor().agent],
            |r| r.get(0),
        )?)
    }

    /// Whether the actor's session already has the handoff of session `id`
    /// as it is now, in its current epoch: injected at the start or read in
    /// full since its text last changed (#223), by event id (#252). A
    /// model's rewrite of a draft handoff is the version that was given
    /// (#333): not given again, and taken over by recording.
    pub fn handoff_given(&self, id: i64) -> Result<bool> {
        let Some(session) = self.actor().session_id else {
            return Ok(false);
        };
        // Given in this version: one rewritten since is new to it (#223),
        // even in the same second (#252).
        Ok(self.connection().query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM injections j
                                 WHERE j.session_id = ?1 AND j.target_type = 'session'
                                   AND j.target_id = ?2 AND j.title_only = 0 AND j.agent IS ?3
                                   AND j.epoch = (SELECT context_epoch FROM sessions WHERE id = ?1)
                                   AND {})",
                crate::store::handoff_seen("j", "?2")
            ),
            params![session, id, self.actor().agent],
            |r| r.get(0),
        )?)
    }

    /// When this session last got item `id` whole, or its changes, in its
    /// current context epoch: injected by a hook or pulled with `show`, not
    /// as a title line. With the time comes the last event its text was
    /// read after (`None` in a row recorded before that column). `None`
    /// without a session, and after a compaction or a `/clear`, which start
    /// a new epoch: the conversation lost it (#128).
    pub fn item_given_at(&self, id: i64) -> Result<Option<(String, Option<i64>)>> {
        let Some(session) = self.actor().session_id else {
            return Ok(None);
        };
        Ok(self
            .connection()
            .query_row(
                "SELECT at, seen_event FROM injections
                  WHERE session_id = ?1 AND target_type = 'item' AND target_id = ?2
                    AND title_only = 0 AND agent IS ?3
                    AND epoch = (SELECT context_epoch FROM sessions WHERE id = ?1)
                  ORDER BY id DESC LIMIT 1",
                params![session, id, self.actor().agent],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// The item's events after it was given (`seen`, the last event its
    /// text was read after; else strictly after the time `since`) that
    /// change it (not its creation, nor a reverted one), oldest first: what
    /// [`render::changes`] reads.
    pub(super) fn item_events_since(
        &self,
        id: i64,
        since: &str,
        seen: Option<i64>,
    ) -> Result<Vec<crate::Event>> {
        Ok(self
            .item_events(id)?
            .into_iter()
            .filter(|e| {
                seen.map_or(e.at.as_str() > since, |m| e.id > m)
                    && e.reverted_at.is_none()
                    && !(e.target_type == "item" && e.action == "create")
            })
            .collect())
    }

    /// What `show` answers (#128). The whole item ([`render::detail_with`])
    /// when the history or the full item is asked for, without a session,
    /// when this conversation has not got it since its last compaction or
    /// `/clear`, or when it may be another conversation's
    /// ([`Store::set_whole_items`], #720). Otherwise it still has it, so only what changed since
    /// ([`render::changes`]), or one line that nothing did.
    pub fn show_text(&self, id: i64, history: render::History, full: bool) -> Result<String> {
        let d = self.show(id)?;
        if full || self.whole_items || history != render::History::Hidden {
            return Ok(render::detail_with(&d, history));
        }
        let Some((since, seen)) = self.item_given_at(id)? else {
            return Ok(render::detail(&d));
        };
        let events = self.item_events_since(id, &since, seen)?;
        Ok(render::changes(&d.item, &since, &events)
            .unwrap_or_else(|| render::unchanged(&d.item, &since))
            + "\n")
    }

    /// What the PreCompact hook tells the compaction summary (#129): the
    /// items this conversation has in its current epoch (given whole or as
    /// changes, or written by this session), each as its current title
    /// line, so the summary takes their state from here instead of
    /// rebuilding it from a delivery and the changes after it (#128),
    /// which lie in different parts of the conversation. The summary names
    /// them; nomd sends them again after the compaction. `None` without a
    /// session or without such items.
    pub fn compact_instructions(&self) -> Result<Option<String>> {
        let Some(session) = self.actor().session_id else {
            return Ok(None);
        };
        let conn = self.connection();
        // Most recent first: the last delivery, or the last write since the
        // epoch began (by event id after a reset that recorded it).
        let mut stmt = conn.prepare(
            "WITH s AS (SELECT context_epoch AS epoch, context_reset_at AS reset_at,
                               context_reset_event AS reset_event
                          FROM sessions WHERE id = ?1),
                  had(id, at) AS (
                    SELECT i.target_id, i.at FROM injections i, s
                     WHERE i.session_id = ?1 AND i.epoch = s.epoch AND i.agent IS ?2
                       AND i.target_type = 'item' AND i.title_only = 0
                    UNION ALL
                    SELECT CAST(e.target_id AS INTEGER), e.at FROM events e, s
                     WHERE e.session_id = ?1 AND e.agent IS ?2 AND e.target_type = 'item'
                       AND (CASE WHEN s.reset_event IS NOT NULL THEN e.id > s.reset_event
                                 ELSE s.reset_at IS NULL OR e.at > s.reset_at END))
             SELECT id FROM had GROUP BY id ORDER BY MAX(at) DESC, id DESC",
        )?;
        let ids = stmt
            .query_map(params![session, self.actor().agent], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let items: Vec<Item> = ids
            .iter()
            .map(|id| self.get_item(*id))
            .collect::<Result<_>>()?;
        if items.is_empty() {
            return Ok(None);
        }
        let mut out = String::from(COMPACT_INSTRUCTIONS);
        for i in items.iter().take(COMPACT_ITEMS_MAX) {
            out.push_str(&render::item_line(i));
            out.push('\n');
        }
        if items.len() > COMPACT_ITEMS_MAX {
            let _ = writeln!(
                out,
                "(and {} more, older: by number only, if the work needs them)",
                items.len() - COMPACT_ITEMS_MAX
            );
        }
        Ok(Some(out))
    }
}

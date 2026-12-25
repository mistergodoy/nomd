//! Who works on an item: claiming it, starting it and releasing it, one
//! conversation at a time.

use rusqlite::{Connection, OptionalExtension, params};

use super::items::get_item;
use super::lists::{TodoView, todo_view_of};
use super::status::waiting_error;
use super::{Actor, NOW, Store, Writer};
use crate::model::{Item, Kind, Status};
use crate::{Error, Result};

impl Actor {
    /// The claim holder this actor works as: its conversation's in a
    /// session ([`conversation_holder`]), `cli` without one.
    pub fn holder(&self) -> String {
        match self.session_id {
            Some(id) => conversation_holder(id, self.agent.as_deref()),
            None => "cli".to_owned(),
        }
    }
}

impl Store {
    /// Atomically reserves a task, bug or debt for `by` (an agent/session
    /// name). A claim is held on started work only, so claiming an open
    /// item moves it to in_progress (refused while it waits on another).
    /// Claiming again by the same holder is a no-op. Refused for a
    /// conversation of a session that has ended, as every claim is (#644).
    pub fn claim(&mut self, id: i64, by: &str) -> Result<()> {
        let by = holder_given(by)?;
        self.write(|w| w.claim(id, by))
    }

    /// Starts work on an item (#215): `id`, or the first of the to-do
    /// list (the worktree's focus applies) that no other holder has
    /// ([`Store::start_next`] with no topic). Claims it for `by` and moves
    /// it to in_progress. Returns its id.
    ///
    /// The item is read, claimed and moved in one write transaction
    /// (#321): checked first and claimed after, an item another process
    /// put to the owner in between was started over the question; and a
    /// status change that failed left the item claimed and not started.
    pub fn start_item(&mut self, id: Option<i64>, by: &str) -> Result<i64> {
        match id {
            Some(id) => self.atomically(|s| s.start_locked(id, by)),
            None => self.start_next(by, &[], false, false),
        }
    }

    /// [`Store::start_item`] of item `id`, under the write lock.
    fn start_locked(&mut self, id: i64, by: &str) -> Result<i64> {
        // Nothing is claimed for work that cannot start.
        let cur = self.get_item(id)?;
        match cur.status {
            Status::Review => {
                return Err(Error::invalid(format!(
                    "item {id} is in review: start it with review to review it (another \
                     conversation than the one that submitted it); to work on it again, \
                     return it from review (set_status in_progress with what is missing)"
                )));
            }
            Status::AwaitingOwner => {
                return Err(Error::invalid(format!(
                    "item {id} waits on the owner: {}. Show them the question and its \
                     alternatives, and record the answer (set_status in_progress with choice, \
                     or answer)",
                    cur.blocked_reason.as_deref().unwrap_or("")
                )));
            }
            Status::InProgress => {}
            _ => waiting_error(&self.conn, id)?,
        }
        self.claim(id, by)?;
        if self.get_item(id)?.status != Status::InProgress {
            self.set_status(id, Status::InProgress, None)?;
        }
        Ok(id)
    }

    /// Starts the first item of the to-do list as `todo` lists it with the
    /// same filter ([`Store::todo_view`], #635) that no other holder has:
    /// with `tags`, of any of those topics (every one with `all_tags`),
    /// whatever the worktree's focus; without, of the focus unless
    /// `all_topics`. Claims it for `by` and moves it to in_progress, as
    /// [`Store::start_item`] does. Returns its id.
    ///
    /// The list is read and its first item claimed in one write
    /// transaction (review of #635): read first and claimed after, two
    /// sessions took the same first item and the one that lost was
    /// refused with a second one there; and a tag or focus changed in
    /// between let an item that had left the list be taken.
    pub fn start_next(
        &mut self,
        by: &str,
        tags: &[String],
        all_tags: bool,
        all_topics: bool,
    ) -> Result<i64> {
        let by = holder_given(by)?;
        self.write(|w| {
            let view = todo_view_of(
                w.conn,
                w.actor.worktree.as_deref(),
                tags,
                all_tags,
                all_topics,
            )?;
            let next = view
                .items
                .iter()
                // What another conversation holds is its work. Open work
                // has no claim (the database holds one on started work
                // only): the first is taken.
                .find(|i| i.claimed_by.as_deref().is_none_or(|h| h == by))
                .map(|i| i.id);
            let Some(id) = next else {
                return Err(nothing_to_do(&view, tags, all_tags));
            };
            // Open, unheld and waiting on nothing (the list's test), under
            // the same lock: the claim moves it to in_progress.
            w.claim(id, by)?;
            Ok(id)
        })
    }

    /// Releases a claim. With `by`, only that holder's claim is released
    /// (or, for a session's main conversation, one of its subagents').
    pub fn release(&mut self, id: i64, by: Option<&str>) -> Result<()> {
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let Some(holder) = cur.claimed_by.as_deref() else {
                return Err(Error::invalid(format!("item {id} is not claimed")));
            };
            if let Some(by) = by.map(str::trim)
                && by != holder
                && holder.split_once('/').is_none_or(|(s, _)| s != by)
            {
                return Err(Error::invalid(format!(
                    "item {id} is claimed by {holder}, not {by}"
                )));
            }
            w.conn.execute(
                &format!(
                    "UPDATE items SET claimed_by = NULL, claimed_at = NULL, updated_at = {NOW}
                     WHERE id = ?1"
                ),
                [id],
            )?;
            w.event(
                "item",
                &id.to_string(),
                "update",
                Some("claimed_by"),
                Some(holder),
                None,
            )
        })
    }
}

impl Writer<'_> {
    /// Releases every claim held by `holder`, and by its subagents
    /// (`holder/…`) when it is a session: at the end of that session or
    /// subagent. Signed by no session nor subagent (#285): nomd lets the
    /// claims go, no conversation worked by it. Signed by whoever ends the
    /// session (itself at SessionEnd, or the session whose start closes it
    /// when it died), they counted as that one's writes: an item it changed
    /// in its draft, and a handoff the Stop hook asked for again.
    ///
    /// Each event's old value is the holder the item had, a subagent's
    /// included (#324): the history says who held it.
    pub(crate) fn release_claims(&self, holder: &str) -> Result<()> {
        let claimed: Vec<(i64, String)> = self
            .conn
            .prepare(
                "SELECT id, claimed_by FROM items
                  WHERE claimed_by = ?1 OR claimed_by LIKE ?1 || '/%'",
            )?
            .query_map([holder], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (item, held_by) in claimed {
            self.release_claim(item, &held_by)?;
        }
        Ok(())
    }
}

/// The claim holder `by` names, trimmed; refused empty.
fn holder_given(by: &str) -> Result<&str> {
    let by = by.trim();
    if by.is_empty() {
        return Err(Error::invalid("claim holder is empty"));
    }
    Ok(by)
}

/// The session whose conversation the claim holder `holder` is
/// (`session-N`, `session-N/<agent>`: [`conversation_holder`]); `None` for
/// another holder (`cli`, a name given).
fn holder_session(holder: &str) -> Option<i64> {
    holder
        .strip_prefix("session-")?
        .split('/')
        .next()?
        .parse()
        .ok()
}

/// Refuses the claim of item `id` for `holder` when it is a conversation of
/// a session that has ended (#644): its end released its claims, and none
/// would release this one, which would keep the item from every later
/// conversation until `verify --fix`. Read in the transaction that writes
/// the claim, after the one that ends the session or before it, which then
/// releases the claim: an MCP server that comes to a session as its last
/// server ends it never holds an item for it.
pub(super) fn refuse_ended_holder(conn: &Connection, id: i64, holder: &str) -> Result<()> {
    let Some(session) = holder_session(holder) else {
        return Ok(());
    };
    let ended: Option<Option<String>> = conn
        .query_row(
            "SELECT ended_at FROM sessions WHERE id = ?1",
            [session],
            |r| r.get(0),
        )
        .optional()?;
    match ended {
        Some(Some(_)) => Err(Error::invalid(format!(
            "item {id} is not claimed for {holder}: session {session} has ended, and its end \
             released its claims; none would release this one. Nothing was written"
        ))),
        _ => Ok(()),
    }
}

/// Why [`Store::start_next`] found nothing to start in `view`, the list
/// read with `tags` (every one with `all_tags`). The refusal names the
/// filter: an empty list in it is not an empty to-do list.
fn nothing_to_do(view: &TodoView, tags: &[String], all_tags: bool) -> Error {
    use std::fmt::Write as _;
    let mut msg = String::from("nothing to do");
    if !tags.is_empty() {
        let every = if all_tags { ", every one" } else { "" };
        let _ = write!(msg, " in the topics given ({}{every})", tags.join(", "));
    } else if !view.focus.is_empty() {
        let _ = write!(msg, " in this worktree's focus ({})", view.focus.join(", "));
    }
    msg.push_str(": the to-do list is empty");
    if !tags.is_empty() || !view.focus.is_empty() {
        msg.push_str(" there");
    }
    msg.push_str(", or other sessions hold what is in it");
    if view.outside > 0 {
        let _ = write!(
            msg,
            "; outside the focus: {} more (start with all topics takes from them)",
            view.outside
        );
    }
    Error::invalid(msg)
}

impl Writer<'_> {
    /// [`Store::claim`] in the write's transaction, for `by` already
    /// trimmed and not empty: [`Store::start_next`] reads the list and
    /// claims its first item under one lock.
    fn claim(&self, id: i64, by: &str) -> Result<()> {
        // A claim keeps one session on a piece of work (#46): tasks, bugs
        // and debts. Decisions and notes are knowledge, not worked on
        // (#214): a claim would only keep others from superseding or
        // closing them.
        let before = get_item(self.conn, id)?;
        let kind = before.kind;
        if before.status == Status::Review && before.claimed_by.as_deref() != Some(by) {
            return Err(Error::invalid(format!(
                "item {id} is in review: start it with review to review it (another \
                 conversation than the one that submitted it)"
            )));
        }
        if !matches!(kind, Kind::Task | Kind::Bug | Kind::Debt) {
            return Err(Error::invalid(format!(
                "item {id} is a {kind}: decisions and notes are not claimed, only tasks, bugs \
                 and debts. show it to read it with its links; update_item to change it"
            )));
        }
        // A claim is held on started work only (audit of 10/12/2026):
        // claiming what is open starts it, unless it waits on another.
        if before.status == Status::Open && before.claimed_by.is_none() {
            waiting_error(self.conn, id)?;
        }
        refuse_ended_holder(self.conn, id, by)?;
        let n = self.conn.execute(
            &format!(
                "UPDATE items SET claimed_by = ?1, claimed_at = {NOW}, updated_at = {NOW},
                        status = CASE status WHEN 'open' THEN 'in_progress' ELSE status END
                 WHERE id = ?2 AND claimed_by IS NULL
                   AND status NOT IN ('done','discarded')"
            ),
            params![by, id],
        )?;
        if n == 1 {
            if before.status == Status::Open {
                self.event(
                    "item",
                    &id.to_string(),
                    "update",
                    Some("status"),
                    Some("open"),
                    Some("in_progress"),
                )?;
            }
            return self.event(
                "item",
                &id.to_string(),
                "update",
                Some("claimed_by"),
                None,
                Some(by),
            );
        }
        let cur = get_item(self.conn, id)?;
        match cur.claimed_by.as_deref() {
            Some(holder) if holder == by => Ok(()),
            // A subagent works for its session's main conversation: the
            // main one's claim covers it (#150).
            Some(holder) if by.split_once('/').is_some_and(|(s, _)| s == holder) => Ok(()),
            // The main conversation takes back its own subagent's claim.
            Some(holder) if holder.split_once('/').is_some_and(|(s, _)| s == by) => {
                self.conn.execute(
                    &format!("UPDATE items SET claimed_by = ?1, updated_at = {NOW} WHERE id = ?2"),
                    params![by, id],
                )?;
                self.event(
                    "item",
                    &id.to_string(),
                    "update",
                    Some("claimed_by"),
                    Some(holder),
                    Some(by),
                )
            }
            Some(holder) => Err(Error::invalid(format!(
                "item {id} is claimed by {holder} (to know when it closes, leave `nomd watch \
                 --item {id}` running in the background)"
            ))),
            None => Err(Error::invalid(format!("item {id} is {}", cur.status))),
        }
    }
}

/// Refused when another session is working on `cur` (#224): its status is
/// not changed from here. A subagent goes with its session; a person (no
/// session) may. The owner's answer is the owner's, and does not ask.
pub(super) fn held_elsewhere(actor: &Actor, cur: &Item) -> Result<()> {
    if let (Some(sid), Some(holder)) = (actor.session_id, cur.claimed_by.as_deref())
        && holder.split('/').next() != Some(session_holder(sid).as_str())
    {
        let id = cur.id;
        return Err(Error::invalid(format!(
            "item {id} is claimed by {holder}: another session is working on it. \
             Leave its status to that session, or, if it is gone, release the \
             claim first (nomd release {id})"
        )));
    }
    Ok(())
}

/// Claim holder name of a session (what the MCP server claims items as).
pub fn session_holder(session_id: i64) -> String {
    format!("session-{session_id}")
}

/// Claim holder name of a session's conversation: the session's for the
/// main one, `session-N/<agent_id>` for a subagent's (#150), so two
/// subagents of one session keep off each other's items.
pub fn conversation_holder(session_id: i64, agent: Option<&str>) -> String {
    match agent {
        Some(a) => format!("session-{session_id}/{a}"),
        None => session_holder(session_id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NewItem;

    /// Another session starts, and takes the topic off the first item,
    /// between one session's read of the to-do list and its claim of the
    /// first item (review of #635): a trace on the first one's connection
    /// makes the second, which does not wait for the lock, try both at
    /// the statement after the read of the items' topics, the last of the
    /// list's. Read first and claimed after, the second took the first
    /// item there, and the first session was refused with a second item
    /// in the list (and would have taken the first one out of its topic
    /// had the other only changed the topic). Read and claimed in one
    /// write transaction, nothing lands in between: the first session
    /// takes the first item, of the topic still, and the second, after
    /// it, the next one, not a refusal.
    #[test]
    fn nothing_lands_between_reading_the_list_and_claiming_its_first_item() {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, Actor::default()).unwrap();
        let seen = s.list_topics().unwrap().0;
        s.create_topic(
            crate::topics::NewTopic {
                name: "parser".into(),
                description: "Lexer, parser and syntax errors of the input".into(),
                seen_version: Some(seen),
                ..Default::default()
            },
            &crate::topics::NoJudge,
        )
        .unwrap();
        let ids: Vec<i64> = ["Fix the lexer", "Parse the flags"]
            .into_iter()
            .map(|title| {
                let mut new = NewItem::new(Kind::Task, title);
                new.tags = vec!["parser".into()];
                s.create_item(new).unwrap()
            })
            .collect();
        let (first, second) = (ids[0], ids[1]);
        let parser = vec!["parser".to_owned()];

        // The other session, which gives up at once on a held lock (the
        // trace runs in this thread: it could not wait for this one).
        let mut other = Store::open(&db, Actor::default()).unwrap();
        other
            .connection_mut()
            .busy_timeout(std::time::Duration::ZERO)
            .unwrap();
        let tried: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = Arc::clone(&tried);
        let topic = parser.clone();
        let mut read = false;
        s.connection_mut()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(move |event: TraceEvent<'_>| {
                    let TraceEvent::Stmt(_, sql) = event else {
                        return;
                    };
                    let mut log = log.lock().unwrap();
                    if read && log.is_empty() {
                        log.push(format!(
                            "{:?}",
                            other.start_next("session-2", &topic, false, false)
                        ));
                        log.push(format!("{:?}", other.remove_tag(first, "parser")));
                    }
                    read |= sql.contains("FROM tags ORDER BY item_id, name");
                }),
            )
            .unwrap();
        let taken = s.start_next("session-1", &parser, false, false);
        s.connection_mut()
            .trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
            .unwrap();

        let tried = tried.lock().unwrap();
        assert_eq!(taken.unwrap(), first, "{tried:?}");
        assert_eq!(tried.len(), 2, "{tried:?}");
        for t in tried.iter() {
            assert!(t.contains("DatabaseBusy"), "{t}");
        }
        let i = s.get_item(first).unwrap();
        assert_eq!(
            (i.status, i.claimed_by.as_deref()),
            (Status::InProgress, Some("session-1"))
        );
        assert_eq!(s.tags_by_item().unwrap()[&first], parser);

        // The other session, after it, takes the next one.
        let mut other = Store::open(&db, Actor::default()).unwrap();
        assert_eq!(
            other
                .start_next("session-2", &parser, false, false)
                .unwrap(),
            second
        );
    }
}

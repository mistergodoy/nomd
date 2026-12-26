//! The session each call works in, and the end of those the server opened.
//!
//! Each tool call works in the conversation that makes it. Claude Code sends
//! the call's `tool_use_id` in `_meta` (`claudecode/toolUseId`; Codex's
//! `callId`, `Harness::meta_call_id`, #649), and nomd's PreToolUse hook, which
//! Claude Code gives the call's session, records which conversation made it
//! (`hook/tool_calls.rs`): the session, and the subagent if one did. The
//! server's process lives as long as Claude Code's, which after a `/clear`
//! goes on in another session (#254): only the call says which. A subagent
//! calls the same server, in the same session, but has a conversation of its
//! own (#146, `Actor::agent`): `show` gives it the whole item the first time
//! even if the main conversation has it, and what it writes is its own.
//!
//! Without that record (no hook), the call works in the session its
//! `_meta` names, where the harness sends one (OpenCode's
//! `ai.opencode/sessionID`, ChatGPT's `openai/session`:
//! `harness::META_SESSION`, #648; Codex's `sessionId` for Codex's server,
//! #649), per call: one server serves every
//! conversation of its folder there. Open, it is joined; otherwise the
//! server opens it under that id, or reopens it if it ended, as
//! SessionStart would (#644, below): with no hook, each conversation still
//! has its session, however their calls interleave in the one process or
//! go from one process to another. The `_meta` comes before the
//! environment, which is the process's, not the call's, and may be
//! inherited from another harness's shell (#655). Without a session in
//! `_meta`, the open session whose id the harness passes in its
//! environment (`Harness::session_env`: Claude Code's
//! `CLAUDE_CODE_SESSION_ID`, undocumented, observed in Claude Code
//! 2.1.337); if it ended (a `/clear`), the latest open session of its
//! worktree that the hooks of the server's harness opened (`--harness`,
//! Claude Code without it), which may be another conversation's, never
//! another harness's nor one a server opened for a conversation of its own
//! (a session keeps who opened it, schema v30, #644); without such hooks,
//! it starts its own. It does so on the first tool call, not on
//! `initialize`, so a health check opens no session. Every event it writes
//! carries that session. A session it opens gets the maintenance the
//! SessionStart hook does (#539, `State::maintain`): without hooks nothing
//! else would back the database up or end the sessions of killed servers.
//!
//! The server is told the harness that runs it (`nomd mcp --harness <h>`,
//! Claude Code without it): its instructions point to the guide only where
//! that harness's nomd start hook brings the guide, and give it whole
//! everywhere else (`Harness::start_hook_installed`, #82): with the MCP
//! server alone (no hooks, or another harness's), the instructions are the
//! only way the guide reaches the agent (#647). A harness that does not
//! read them (Kimi Code) gets no guide that way (#650).
//!
//! The sessions the MCP servers opened, the servers end (#317): no
//! SessionEnd hook will, and their claims would keep the items they left
//! in progress from every later conversation. A server does so when its
//! client goes, closing stdin (how the MCP specification has a client stop
//! a stdio server), once the calls under way have stopped, as SessionEnd
//! does: their claims released, each draft made its handoff if it left
//! none, which the next conversation gets as pending. Its own, with no id,
//! it always ends. One opened under the id of a call's `_meta` may have
//! more than one server working in it: the conversation resumed in another
//! process while the first runs, or after it died. Every server that
//! opens, reopens or enters such a session, whichever way leads it there
//! (the call's `_meta`, the environment, the hook's record, the guess: one
//! gateway, `State::enter`), is one of its owners (`owners`, next to the
//! database, by its own path), and only the last of them to stop ends it:
//! the one that opened it does not end it, nor release its claims, under
//! another that works in it, and the one that resumed it after the first
//! died does end it (#644). A server reads such a session under the
//! owners' lock, where no server ends one, before it notes itself and
//! works in it: one its last server ended as this one came to it, it
//! reopens, its owner; not one ended otherwise (its harness's SessionEnd
//! hook, `verify --fix`), which the session keeps as who ended it
//! (`sessions.ended_by`). No claim is taken for a session that has ended
//! (`Store::claim`). A server that cannot note itself among the owners is
//! refused the call, and a session it would open or reopen stays as it
//! was. A session a hook opened, or took over, is left to its
//! hooks, also one taken over in the instant its last server ends it: who
//! opened it is read by the update that ends it, in one transaction
//! (`Store::close_session_opened_by`). A server killed instead, or
//! crashed, leaves its sessions open until another of their owners stops,
//! or `verify --fix` finds them quiet for a day (by their calls, #296).
//! Without hooks a session lasts as long as its servers: a conversation
//! compacted under it stays in it (no hook says so), and `show` gives only
//! what changed since unless asked `full`; one the harness closed while
//! the process goes on (another OpenCode conversation of the folder) keeps
//! its session, and its claims, open until then.
//!
//! Each call also works where its conversation is (#454): the server stays
//! in the folder it started in, while the session goes into another
//! worktree (`cd`, EnterWorktree) and a subagent may work in one of its
//! own. The hook records the folder the call is made from, and git is read
//! there: what the call writes takes that worktree's branch, as the CLI in
//! the agent's shell does, so `nomd branch discard` reverts it with the
//! rest of the branch's work; `todo` goes by that worktree's focus. An
//! archived markdown file goes back into the worktree it was archived
//! from, whichever asks (#421), and into the call's only when that one is
//! gone or the file was archived before nomd kept the worktree (schema
//! v28). Without the record, the
//! worktree the session's hooks last read HEAD in (`commit_worktree`,
//! #261), which lags a move made during the turn; without either, the
//! server's folder. The branch is read again at each write, since it can
//! change while the server runs; a read reads git only when the folder
//! changed.

use std::path::Path;

use nomd_core::{SessionBy, SessionKey, SessionSeen, Store};

use super::{Nomd, State, said};
use crate::harness::Harness;
use crate::owners::{Held, Owner, Owners};

/// A session this server ends when it stops (#317).
pub(super) enum Own {
    /// One it started with no id, which no other process joins.
    Alone,
    /// One an MCP server opened under the id a call's `_meta` named, which
    /// this server opened, reopened or entered, and another server may work
    /// in too (#644): ended only if none is left. Its file among the
    /// session's owners (`owners`).
    Shared(Owner),
}

/// How a call comes to the session it works in, whichever leads it there
/// ([`State::enter`], #644).
#[derive(Clone, Copy)]
pub(super) enum Way<'a> {
    /// The id the call's `_meta` names (#648): the session is opened under
    /// it, or reopened, when none with it is open.
    Meta(&'a str),
    /// The id the harness passes in the environment
    /// (`Harness::session_from_env`): only a session open with it.
    Env(&'a str),
    /// A session found otherwise: the call's record by the PreToolUse hook
    /// (#254), or the server's guess among its harness's (#61).
    Found(i64),
}

impl State {
    /// Points the store's branch and worktree at the folder `dir`, where
    /// the call works (#454). A write reads them again once per call: the
    /// branch may have changed since (`fresh`, #61). A read only when the
    /// folder changed: it goes by the worktree (its focus), which a folder
    /// keeps. An error when git does not answer there (#341): the call would
    /// write with no branch, or on that of the folder before.
    pub(super) fn go_to(
        &mut self,
        dir: &Path,
        write: bool,
        fresh: &mut bool,
    ) -> Result<(), String> {
        if self.at != dir || (write && !*fresh) {
            let (branch, worktree) = crate::location_of(dir).map_err(|e| e.to_string())?;
            self.store.set_location(branch, worktree);
            self.at = dir.to_owned();
            *fresh = true;
        }
        Ok(())
    }

    /// What the SessionStart hook does besides its context, for a session
    /// this server opened, which had no such hook (#539): sessions left
    /// open by servers killed with their client are ended and their claims
    /// released, the light checks repair what they can, and the daily backup
    /// and the slow checks go to a process of their own (`upkeep`). Never
    /// fails the call.
    pub(super) fn maintain(&mut self) {
        let dir = self.at.clone();
        let notes = crate::hook::maintenance(&mut self.store, &self.db, &dir);
        self.attention = crate::hook::attention(&notes);
        crate::upkeep::spawn(&mut self.store, &self.db, &dir);
    }

    /// Enters the session `way` leads to and makes it the actor's: the one
    /// way of this server into a session, whichever names it (#644). Says
    /// which, or `None` when the environment's is not open ([`Way::Env`]).
    ///
    /// A session a hook opened, or took over, is only worked in: its hooks
    /// end it. One an MCP server opened under the id of a call's `_meta`
    /// makes this server one of its owners, which end it, the last of them
    /// to stop, however the server came to it: the `_meta` of the call
    /// (the conversation resumed in this process while the server that
    /// opened it runs, or after it died), the environment (an agent started
    /// with the id of a conversation another server opened), the record or
    /// the guess. Otherwise the one that opened it would end it, releasing
    /// the claims of this one under it, or, dead, leave it open when this
    /// one stops. The `_meta`'s, not open, is opened under its id, or
    /// reopened if it ended, as SessionStart would, and this server is its
    /// owner: each conversation of the harness has its own session, however
    /// their calls interleave in one process or go from one process to
    /// another.
    ///
    /// The order is what keeps a session from ending under a server that
    /// comes to it (review of 0b253b4). A server ends a session only under
    /// the owners' lock, the last of its owners (`end_own_sessions`). So this
    /// one goes by a read without the lock only where no server's end can
    /// change what it found: a session it owns already (no other server
    /// ends one while this one holds its file), a hook's that is open (a
    /// server ends only one a server opened, and an open one does not
    /// become a server's), the environment's that is not open (over, as
    /// after a `/clear`: left for the guess), the record's or the guess's
    /// that its hooks ended (used as it is; no claim is taken for it,
    /// `Store::claim`). Whether the session is open and who opened it come
    /// from that one read, together. Anything else this server reads again
    /// under the lock, and that read decides: open, it enters, one of the
    /// owners if a server opened it. The `_meta`'s, not open, is opened or
    /// reopened, whoever ended it: the call says its conversation goes on,
    /// as the SessionStart of a resume would. Another that ended is reopened
    /// only if its last server ended it (who ended it comes with the same
    /// read, `SessionSeen::ended_by`), this server its owner, also the
    /// environment's, found open by the first read (the owner's choice,
    /// #647): what would have come of this server noting itself a moment
    /// before, when the other would have left the session open. Ended
    /// otherwise, by its harness's SessionEnd hook (whatever opened it) or
    /// by `verify --fix`, the end stands, as with 0b253b4: the environment's
    /// is left for the guess, the record's or the guess's is used as it is
    /// (review of 650dd97: the server took the end a SessionEnd hook made
    /// of a session a server had opened for its last server's, and reopened
    /// it). It never works unnoted in a session a server opened, nor in one
    /// that ended under it.
    ///
    /// The call is refused if this server cannot note itself among the
    /// session's owners (`owners`): working in it unnoted, it could find
    /// the session ended, and its claims released, by another server that
    /// stopped meanwhile. Nothing is done: a session it opens or reopens is
    /// noted in the transaction that opens it (`Store::open_session_then`),
    /// and stays as it was when the note fails. The next call tries again.
    pub(super) fn enter(&mut self, way: Way<'_>, harness: Harness) -> Result<Option<i64>, String> {
        let State {
            store, own, owners, ..
        } = self;
        let see = |store: &Store| match way {
            Way::Meta(ext) | Way::Env(ext) => store.see_session(SessionKey::External(ext)),
            Way::Found(id) => store.see_session(SessionKey::Id(id)),
        };
        let go_in = |store: &mut Store, id| -> Result<Option<i64>, String> {
            store.set_session(Some(id));
            Ok(Some(id))
        };
        let by_server = |s: &SessionSeen| s.opened_by == Some(SessionBy::Mcp);
        // Without the owners' lock: what no server's end changes.
        let seen = see(store).map_err(said)?;
        match (way, &seen) {
            (_, Some(s)) if s.open && (own.contains_key(&s.id) || !by_server(s)) => {
                return go_in(store, s.id);
            }
            (Way::Env(_), s) if !s.as_ref().is_some_and(|s| s.open) => return Ok(None),
            (Way::Found(_), Some(s)) if !s.open && !by_server(s) => return go_in(store, s.id),
            _ => {}
        }
        meanwhile("seen");
        // Under the owners' lock: no server ends the session from here on.
        let refused = |e: &dyn std::fmt::Display| {
            format!(
                "nomd could not note this MCP server as one that works in this conversation's \
                 session ({e}): another server could end the session, releasing its claims, \
                 while this one works in it. Nothing was done; the next call tries again"
            )
        };
        let owners = owners
            .as_ref()
            .ok_or_else(|| refused(&"the database's path has no folder"))?;
        let refused = |e: std::io::Error| refused(&format!("in {}: {e}", owners.dir().display()));
        let held = owners.lock().map_err(refused)?;
        let ext = match (way, see(store).map_err(said)?) {
            (_, Some(s)) if s.open => {
                if by_server(&s) && !own.contains_key(&s.id) {
                    let owner = owners.take(&held, s.id).map_err(refused)?;
                    own.insert(s.id, Own::Shared(owner));
                }
                return go_in(store, s.id);
            }
            // The `_meta`'s, not open: opened under its id, or reopened,
            // whoever ended it.
            (Way::Meta(ext), _) => ext.to_owned(),
            // One its last server ended (the environment's, since the first
            // read found it open: the owner's choice, #647): reopened, this
            // server its owner.
            (
                _,
                Some(SessionSeen {
                    ended_by: Some(SessionBy::Mcp),
                    external_id: Some(ext),
                    ..
                }),
            ) => ext,
            // Ended otherwise (its hooks, `verify --fix`), the end stands:
            // the environment's is left for the guess, the record's is used
            // as it is.
            (Way::Env(_), _) => return Ok(None),
            (Way::Found(id), _) => return go_in(store, id),
        };
        let note = |id| {
            if own.contains_key(&id) {
                Ok(None)
            } else {
                owners
                    .take(&held, id)
                    .map(Some)
                    .map_err(nomd_core::Error::from)
            }
        };
        let (id, owner) = store
            .open_session_then(Some(&ext), harness.mcp_opener(), note)
            .map_err(|e| match e {
                nomd_core::Error::Io(e) => refused(e),
                e => said(e),
            })?;
        if let Some(owner) = owner {
            own.insert(id, Own::Shared(owner));
        }
        self.opened = true;
        Ok(Some(id))
    }
}

/// A unit test's hook at a step of [`State::enter`] (#644): what the test
/// put for `step` runs there, once, on the thread of the call.
#[cfg(test)]
fn meanwhile(step: &str) {
    let hook = tests::MEANWHILE.with(|m| m.borrow_mut().remove(step));
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(not(test))]
fn meanwhile(_: &str) {}

/// Gives up this server's ownership of session `id` (`owners`) and, when
/// no other server works in it, the owners' lock to end it under.
fn last_owner(owners: Option<&Owners>, id: i64, owner: Owner) -> std::io::Result<Option<Held>> {
    let owners =
        owners.ok_or_else(|| std::io::Error::other("the database's path has no folder"))?;
    let held = owners.lock()?;
    Ok((!owners.give_up(&held, id, owner)?).then_some(held))
}

impl Nomd {
    /// Ends the sessions MCP servers opened that this one is the last to work
    /// in, once its client is gone (#317, #644): with no hooks, no SessionEnd
    /// will, and their claims would keep the items they left in progress from
    /// every later conversation. Its own without `_meta`, and those an MCP
    /// server opened under the id a call's `_meta` named that it works in, one
    /// per conversation, when no other server still works in them (`owners`,
    /// #644): the last to stop ends them, also when the one that opened them
    /// died. As SessionEnd does: at the commit the server's worktree is on,
    /// its claims released, and its draft made its handoff if it left none. A
    /// session a hook opened is left to its hooks, and so is one a hook took
    /// over or ended meanwhile, up to the instant the session would end: who
    /// opened it is read by the update that ends it
    /// (`Store::close_session_opened_by`). A failure goes to stderr: the
    /// session stays open, for `verify --fix`.
    pub(super) fn end_own_sessions(&self) {
        let state = &mut *self.state();
        let own = std::mem::take(&mut state.own);
        if own.is_empty() {
            return;
        }
        let cwd = state.cwd.clone();
        // Git not answering does not leave the session open: it ends on the
        // branch last read.
        if let Err(e) = state.go_to(&cwd, true, &mut false) {
            eprintln!("nomd: {e}");
        }
        let head = nomd_core::git::head_commit(&cwd);
        let State { store, owners, .. } = state;
        store.set_interrupt(None);
        store.set_agent(None);
        for (id, own) in own {
            // The owners' lock, kept while the session ends (`owners`).
            let _held = match own {
                Own::Alone => None,
                Own::Shared(owner) => match last_owner(owners.as_ref(), id, owner) {
                    Ok(Some(held)) => Some(held),
                    // Another server works in it: the last of them ends it.
                    Ok(None) => continue,
                    Err(e) => {
                        eprintln!(
                            "nomd: could not tell whether another MCP server works in session \
                             {id}, so it is left open (`verify --fix` ends it once quiet for a \
                             day): {e}"
                        );
                        continue;
                    }
                },
            };
            store.set_session(Some(id));
            // Only while an MCP server is still who opened it, read in the
            // transaction that ends it: a hook that takes it over meanwhile
            // keeps it, with its claims (#644).
            let ended = store
                .check_version()
                .and_then(|()| store.close_session_opened_by(id, head.as_deref(), SessionBy::Mcp));
            if let Err(e) = ended {
                eprintln!("nomd: ending session {id}, which this server opened: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    use nomd_core::{Actor, Kind, NewItem};

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        /// What the test runs at each step of [`State::enter`]
        /// ([`meanwhile`]), once.
        pub(super) static MEANWHILE: RefCell<HashMap<&'static str, Hook>> =
            RefCell::new(HashMap::new());
    }

    /// Runs `hook` at `step` of the next [`State::enter`] of this thread.
    fn on(step: &'static str, hook: impl FnOnce() + 'static) {
        MEANWHILE.with(|m| m.borrow_mut().insert(step, Box::new(hook)));
    }

    /// The server B of these tests, run by OpenCode, on the database `db`.
    fn server(db: &Path) -> Nomd {
        let store = Store::open(db, Actor::default()).unwrap();
        let dir = db.parent().unwrap().to_owned();
        Nomd::new(store, db.to_owned(), dir.clone(), dir, Harness::OpenCode)
    }

    /// Server A of these tests, and what it left in `db`: session `ses_a`
    /// (`id`), which it opened under the id of a call's `_meta`, and two
    /// tasks, the first claimed by it.
    struct ServerA {
        store: Store,
        id: i64,
        holder: String,
        first: i64,
        second: i64,
    }

    fn server_a(db: &Path) -> ServerA {
        let mut store = Store::open(db, Actor::default()).unwrap();
        let first = store.create_item(NewItem::new(Kind::Task, "A's")).unwrap();
        let second = store.create_item(NewItem::new(Kind::Task, "B's")).unwrap();
        let id = store
            .open_session(Some("ses_a"), Harness::OpenCode.mcp_opener())
            .unwrap();
        let holder = nomd_core::session_holder(id);
        store.claim(first, &holder).unwrap();
        ServerA {
            store,
            id,
            holder,
            first,
            second,
        }
    }

    /// How server B comes to session `ses_a`, whose row is `id`: by the
    /// environment, by the `_meta` of its call, or by the record of the
    /// PreToolUse hook.
    fn way(by: &str, id: i64) -> Way<'static> {
        match by {
            "env" => Way::Env("ses_a"),
            "meta" => Way::Meta("ses_a"),
            _ => Way::Found(id),
        }
    }

    /// Session `id` of `db`: whether it is open, what opened it and what
    /// ended it.
    fn seen(db: &Path, id: i64) -> (bool, Option<SessionBy>, Option<SessionBy>) {
        let s = Store::open(db, Actor::default()).unwrap();
        let seen = s.see_session(SessionKey::Id(id)).unwrap().unwrap();
        (seen.open, seen.opened_by, seen.ended_by)
    }

    const MCP: Option<SessionBy> = Some(SessionBy::Mcp);

    /// Who holds each of the items `ids` of `db`.
    fn holders(db: &Path, ids: &[i64]) -> Vec<Option<String>> {
        let s = Store::open(db, Actor::default()).unwrap();
        ids.iter()
            .map(|id| s.get_item(*id).unwrap().claimed_by)
            .collect()
    }

    /// #644 (review of 0b253b4): server B comes to session `ses_a`, which
    /// server A opened under the id of a call's `_meta`, by the environment
    /// (`NOMD_SESSION_ID`), by the `_meta` of its call, and by the record of
    /// the PreToolUse hook (or the guess); A, the last of its owners, ends
    /// it between B's read finding it open and B noting itself (the test's
    /// hook, there: as A's end does it, under the owners' lock, finding no
    /// other owner, its claim released). B reads the session again under
    /// the lock, finds it ended and reopens it, its owner (#647): its claim
    /// goes into the open session, and B's end ends it, the claim released.
    /// With 0b253b4, B took the session it no longer found open as a
    /// server's for a hook's, and worked in it ended and unnoted, its claim
    /// held for a session that was over. A server that comes by the
    /// environment after the end finds it over, as after a `/clear`: it
    /// goes to the guess, and does not reopen it; by the record, it reopens
    /// it, its owner.
    #[test]
    fn a_server_reopens_the_session_its_last_owner_ends_as_it_comes_in() {
        for by in ["env", "meta", "record"] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("state.db");
            let ServerA {
                store: mut a,
                id,
                holder,
                first,
                second,
            } = server_a(&db);
            let path = db.clone();
            on("seen", move || {
                let owners = Owners::of(&path).unwrap();
                let held = owners.lock().unwrap();
                assert!(!owners.owned(&held, id).unwrap());
                assert!(a.close_session_opened_by(id, None, SessionBy::Mcp).unwrap());
            });
            let b = server(&db);
            {
                let mut state = b.state.lock().unwrap();
                let entered = state.enter(way(by, id), Harness::OpenCode);
                assert!(
                    MEANWHILE.with(|m| m.borrow().is_empty()),
                    "A ended it (by {by})"
                );
                assert_eq!(entered, Ok(Some(id)), "by {by}");
                assert!(
                    matches!(state.own.get(&id), Some(Own::Shared(_))),
                    "by {by}"
                );
                state.store.claim(second, &holder).unwrap();
            }
            assert_eq!(seen(&db, id), (true, MCP, None), "by {by}");
            assert_eq!(
                holders(&db, &[first, second]),
                [None, Some(holder.clone())],
                "by {by}"
            );
            b.end_own_sessions();
            assert_eq!(seen(&db, id), (false, MCP, MCP), "by {by}");
            assert_eq!(holders(&db, &[first, second]), [None, None], "by {by}");

            let late = server(&db);
            let mut state = late.state.lock().unwrap();
            assert_eq!(state.enter(Way::Env("ses_a"), Harness::OpenCode), Ok(None));
            assert!(state.own.is_empty());
            assert_eq!(seen(&db, id), (false, MCP, MCP), "by {by}");
            assert_eq!(state.enter(Way::Found(id), Harness::OpenCode), Ok(Some(id)));
            assert!(
                matches!(state.own.get(&id), Some(Own::Shared(_))),
                "by {by}"
            );
            assert_eq!(seen(&db, id), (true, MCP, None), "by {by}");
        }
    }

    /// #644 (review of 650dd97): server B comes to session `ses_a`, which
    /// server A opened under the id of a call's `_meta`, by the environment
    /// (`NOMD_SESSION_ID`), by the `_meta` of its call and by the record of
    /// the PreToolUse hook (or the guess); between B's read finding it open
    /// and B's read under the owners' lock, the session ends otherwise than
    /// by its last server (the test's hook, there): by the harness's
    /// SessionEnd hook, as the hook ends it (without the owners' lock, its
    /// opener still a server's), or by `verify --fix`. A's claim goes with
    /// the end. The end stands, kept as the hook's or as no server's: by the
    /// environment, B goes to the guess; by the record, it works in the
    /// session as it is, ended, and owns nothing; neither takes a claim for
    /// it. By the `_meta`, B reopens it, its owner, whoever ended it (the
    /// rule since 0b253b4: the call says its conversation goes on, as the
    /// SessionStart of a resume), and its claim goes into the open session.
    /// With 650dd97, B took the hook's end of a session a server had opened
    /// for its last server's, and reopened it, its owner, by the environment
    /// and by the record: a session its harness had ended on purpose.
    #[test]
    fn a_server_does_not_reopen_a_session_ended_otherwise_as_it_comes_in() {
        for end in ["hook", "verify"] {
            for by in ["env", "meta", "record"] {
                let dir = tempfile::tempdir().unwrap();
                let db = dir.path().join("state.db");
                let ServerA {
                    store: mut a,
                    id,
                    holder,
                    first,
                    second,
                } = server_a(&db);
                on("seen", move || {
                    if end == "hook" {
                        // As the SessionEnd hook does (`hook/events.rs`).
                        assert_eq!(a.attach_session("ses_a").unwrap(), Some(id));
                        a.set_turn_open(false).unwrap();
                        a.end_session_by_hook(None).unwrap();
                    } else {
                        // As `verify --fix` does a quiet one.
                        a.close_session(id, None).unwrap();
                    }
                });
                let ended_by = (end == "hook").then_some(SessionBy::Hook);
                let case = format!("ended by {end}, by {by}");
                let b = server(&db);
                let mut state = b.state.lock().unwrap();
                let entered = state.enter(way(by, id), Harness::OpenCode);
                assert!(MEANWHILE.with(|m| m.borrow().is_empty()), "{case}");
                assert_eq!(holders(&db, &[first]), [None], "{case}");
                let claimed = state.store.claim(second, &holder);
                if by == "meta" {
                    assert_eq!(entered, Ok(Some(id)), "{case}");
                    assert!(matches!(state.own.get(&id), Some(Own::Shared(_))), "{case}");
                    assert_eq!(seen(&db, id), (true, MCP, None), "{case}");
                    claimed.unwrap();
                    drop(state);
                    b.end_own_sessions();
                    assert_eq!(seen(&db, id), (false, MCP, MCP), "{case}");
                    assert_eq!(holders(&db, &[second]), [None], "{case}");
                    continue;
                }
                let into = if by == "env" { None } else { Some(id) };
                assert_eq!(entered, Ok(into), "{case}");
                assert!(state.own.is_empty(), "{case}");
                assert_eq!(seen(&db, id), (false, MCP, ended_by), "{case}");
                assert!(claimed.is_err(), "{case}");
                assert_eq!(holders(&db, &[second]), [None], "{case}");
            }
        }
    }

    /// #644 (review of 0b253b4): the first call that names a session in
    /// its `_meta`, which the server opens (none under that id) or reopens
    /// (ended), is refused when the server cannot note itself among the
    /// session's owners (here a folder where its file would go), and leaves
    /// nothing opened nor reopened: the note is made in the transaction that
    /// opens the session. The next call, once it can, opens it, the server
    /// its owner. With 0b253b4, the session was opened before the note: the
    /// call said nothing was done, and left a session open that no server
    /// would end.
    #[test]
    fn a_session_is_not_opened_for_a_server_that_cannot_note_itself() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, Actor::default()).unwrap();
        let old = s
            .open_session(Some("ses_old"), Harness::OpenCode.mcp_opener())
            .unwrap();
        s.close_session(old, None).unwrap();
        let owners = Owners::of(&db).unwrap();
        // The session `ses_new` would be opened as: the next id.
        let new = old + 1;
        let blocked = |id: i64| {
            owners
                .dir()
                .join(id.to_string())
                .join(std::process::id().to_string())
        };
        for id in [old, new] {
            std::fs::create_dir_all(blocked(id)).unwrap();
        }
        let b = server(&db);
        let mut state = b.state.lock().unwrap();
        for ext in ["ses_new", "ses_old"] {
            let refused = state.enter(Way::Meta(ext), Harness::OpenCode).unwrap_err();
            assert!(
                refused.contains("could not note this MCP server"),
                "{refused}"
            );
        }
        assert_eq!(
            s.see_session(SessionKey::External("ses_new")).unwrap(),
            None
        );
        assert_eq!(seen(&db, old), (false, MCP, None));
        assert!(state.own.is_empty());

        for id in [old, new] {
            std::fs::remove_dir(blocked(id)).unwrap();
        }
        for (ext, id) in [("ses_new", new), ("ses_old", old)] {
            assert_eq!(state.enter(Way::Meta(ext), Harness::OpenCode), Ok(Some(id)));
            assert_eq!(seen(&db, id), (true, MCP, None), "{ext}");
            assert!(matches!(state.own.get(&id), Some(Own::Shared(_))), "{ext}");
        }
    }
}

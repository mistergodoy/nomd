//! MCP server: the tracker as tools the agent calls.
//!
//! Every tool goes through the same `Store` operations, the single write
//! path (#13), as the CLI, which the agent uses without the tools. Refusals
//! (validation, constraints, triggers) come back as tool errors the agent
//! can read and act on. Ids are lenient (`12`, `"12"`, `"#12"`, and `item` /
//! `item_id` for `id`) because models get them wrong in those ways. Any
//! other parameter a tool does not have is refused by name, and nothing is
//! written (#318): dropped, what only it said would be lost behind an
//! answer of success.
//!
//! Each tool call works in the conversation that makes it. Claude Code
//! sends the call's `tool_use_id` in `_meta` (`claudecode/toolUseId`;
//! Codex's `callId`, `Harness::meta_call_id`, #649), and
//! nomd's PreToolUse hook, which Claude Code gives the call's session,
//! records which conversation made it (`hook.rs`): the session, and the
//! subagent if one did. The server's process lives as long as Claude
//! Code's, which after a `/clear` goes on in another session (#254): only
//! the call says which. A subagent calls the same server, in the same
//! session, but has a conversation of its own (#146, `Actor::agent`):
//! `show` gives it the whole item the first time even if the main
//! conversation has it, and what it writes is its own.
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
//!
//! Each call also goes into the session's log (`calls`, #499,
//! `nomd_core::session_log`) once answered: the tool, its arguments as
//! JSON (long texts cut), what it failed with or what its answer weighed,
//! with the time and the last event of when it started. A call refused
//! before its work (arguments that do not parse) goes there in the
//! conversation the PreToolUse hook recorded for it.
//!
//! A panic in a tool (a bug in nomd) answers that call with a tool error
//! carrying the panic's message, instead of a call that never answers
//! (#255); the server goes on. The lock the panic left poisoned is taken
//! back: the unwinding rolled back the transaction the tool had open, and
//! every call sets the session, subagent and branch again.
//!
//! Each call runs on a thread of its own (#314): the tools are blocking
//! functions, and some wait seconds on a judge (the one of what is already
//! recorded, the second opinion, the related decisions, the topics). On
//! the runtime's only thread, the server read nothing meanwhile: neither
//! another conversation's call nor the client's cancellation of this one.
//! The store is still one, behind a lock, so the calls take turns on it;
//! every judge is asked outside it (#535): what it is to read is taken
//! under the lock, and what the call writes or records as given goes by its
//! answer under the lock again. A call the client cancelled
//! (`notifications/cancelled`; rmcp then drops its answer) stops before
//! its next write: the store is given the call's cancellation
//! (`Store::set_interrupt`), and refuses from then on to start a write or
//! to record anything as given to the conversation. So a `show` cancelled
//! while the related decisions are judged leaves the item not given, and
//! a `create_item` cancelled while its judges read creates nothing: both,
//! the one of what is already recorded and the second opinion, read
//! before the item is written (`kind_judge::alongside`). What a call wrote
//! before the cancellation stands, and the session's log records the call
//! as cancelled. `claim`, `start` and `set_status in_progress` write the
//! claim before the related decisions are judged: one cancelled then
//! leaves the item in progress under its conversation's claim, as a panic
//! leaves what was written (#448), and the conversation sees it so in
//! `todo` or when it calls again (the owner's answer on #314: left so).
//! `create_item` writes after its judges: what is left is the few
//! milliseconds of the write and the reads after it.
//!
//! The tools' annotations (#661) speak only of what a call writes in the
//! project, by the owner's decision (#805). `open_world_hint` is false in
//! every tool, those that ask an external judge included (`create_item`,
//! `start` or the first `show` of an item, for example): what goes to a
//! judge is listed in the README ("What leaves the machine"), and each
//! judge has its own switch. And `todo` and `show` are `read_only_hint`
//! though they record what the conversation was given: no item changes.
//! With `open_world_hint` true on a tool that writes, Codex would ask for
//! approval before each call of it, and `codex exec` would refuse it (#798).
//!
//! Besides the tools, it serves the handoff skill (`skill.rs`, #521).

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use nomd_core::context::{Piece, RelatedAsk, RelatedRead};
use nomd_core::session_log::{CallVia, NewCall};
use nomd_core::topics::{NewTopic, TopicPatch};
use nomd_core::{
    Interrupt, ItemFilter, ItemPatch, Kept, Kind, LinkKind, NewItem, OpenedBy, PriorityBy, RefKind,
    ReturnPriority, ReturnedPriority, SessionKey, SessionSeen, Status, Store, render,
};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;

use crate::harness::Harness;
use crate::owners::{Held, Owner, Owners};
use crate::similar::{Checked, Via};

tokio::task_local! {
    /// The tool call being served.
    static CALL: CallScope;
}

/// The tool call being served: its `tool_use_id` and the session the
/// harness names (from its `_meta`),
/// where [`Nomd::with`] leaves the conversation it works in and when it
/// started, to record it in the session's log once answered (#499), and
/// whether the client cancelled it (#314).
struct CallScope {
    id: Option<String>,
    /// The session the call's `_meta` names (`harness::session_from_meta`).
    session: Option<String>,
    /// And its subagent there (`harness::agent_from_meta`).
    agent: Option<String>,
    started: Arc<Mutex<Option<Started>>>,
    cancelled: Interrupt,
}

/// A call's conversation and start, for `calls`.
struct Started {
    session: i64,
    agent: Option<String>,
    mark: nomd_core::session_log::CallMark,
}

#[derive(Clone)]
pub struct Nomd {
    state: Arc<Mutex<State>>,
    /// The guide, or a pointer to it when the SessionStart hook brings it.
    instructions: &'static str,
    /// The root of the project the server started in (`location::root`:
    /// outside git, the folder of the `.nomd`), whose settings say
    /// which nomd hooks are installed; where an archived markdown file goes
    /// back outside git.
    root: PathBuf,
    /// The database's file, as [`State::db`].
    db: PathBuf,
    /// The harness that runs the server (`--harness`): the sessions it
    /// opens are that harness's, and it guesses only among the ones that
    /// harness's hooks opened (#644).
    harness: Harness,
}

/// A session this server ends when it stops (#317).
enum Own {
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
enum Way<'a> {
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

struct State {
    store: Store,
    /// The database's file, next to which compactions wait (#449).
    db: PathBuf,
    /// The folder the server started in.
    cwd: PathBuf,
    /// The folder the store's branch and worktree were last read from.
    at: PathBuf,
    /// The conversation (session and subagent) the instructions were last
    /// recorded for.
    told: Option<(i64, Option<String>)>,
    /// The sessions this server ends when it stops (#317): the one it
    /// started itself, with no hook to open one, and those an MCP server
    /// opened under the id a call's `_meta` named, this one or another,
    /// that it works in, however it came to them ([`State::enter`], #644),
    /// unless another server still works in them.
    own: BTreeMap<i64, Own>,
    /// The MCP servers that work in each session of the database
    /// (`owners`); `None` when its path has no folder.
    owners: Option<Owners>,
    /// The Claude Code id of the session of the last call, by the session
    /// it is: its compactions are looked for at each call (#449), without
    /// reading it again from the database.
    external: Option<(i64, String)>,
    /// This call opened its session, or reopened it: no SessionStart hook
    /// did, nor its maintenance (#539).
    opened: bool,
    /// What that maintenance found and cannot repair, for the next `todo`.
    attention: String,
}

impl State {
    /// Points the store's branch and worktree at the folder `dir`, where
    /// the call works (#454). A write reads them again once per call: the
    /// branch may have changed since (`fresh`, #61). A read only when the
    /// folder changed: it goes by the worktree (its focus), which a folder
    /// keeps. An error when git does not answer there (#341): the call would
    /// write with no branch, or on that of the folder before.
    fn go_to(&mut self, dir: &Path, write: bool, fresh: &mut bool) -> Result<(), String> {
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
    fn maintain(&mut self) {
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
    /// the owners' lock, the last of its owners (`end_own_session`). So this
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
    fn enter(&mut self, way: Way<'_>, harness: Harness) -> Result<Option<i64>, String> {
        let err = |e: nomd_core::Error| e.to_string();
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
        let by_server = |s: &SessionSeen| s.opened_by == Some(OpenedBy::Mcp);
        // Without the owners' lock: what no server's end changes.
        let seen = see(store).map_err(err)?;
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
        let ext = match (way, see(store).map_err(err)?) {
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
                    ended_by: Some(OpenedBy::Mcp),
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
                e => e.to_string(),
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
    Ok((!owners.give_up(&held, id, Some(owner))?).then_some(held))
}

type ToolResult = Result<String, String>;

fn parse<T: FromStr<Err = nomd_core::Error>>(s: &str) -> Result<T, String> {
    s.trim()
        .parse()
        .map_err(|e: nomd_core::Error| e.to_string())
}

fn parse_all<T: FromStr<Err = nomd_core::Error>>(items: &[String]) -> Result<Vec<T>, String> {
    items.iter().map(|s| parse(s)).collect()
}

impl Nomd {
    /// The server, run by `harness`: whose start hook decides between the
    /// guide and a pointer to it in the instructions. `root`: the project's,
    /// from `cwd` (`location::root`).
    pub fn new(store: Store, db: PathBuf, cwd: PathBuf, root: PathBuf, harness: Harness) -> Self {
        let instructions = if harness.start_hook_installed(&root) {
            nomd_core::context::GUIDE_POINTER
        } else {
            nomd_core::context::GUIDE
        };
        Self {
            state: Arc::new(Mutex::new(State {
                store,
                owners: Owners::of(&db),
                db: db.clone(),
                // The store's location was read in `cwd` when it opened.
                at: cwd.clone(),
                cwd,
                told: None,
                own: BTreeMap::new(),
                external: None,
                opened: false,
                attention: String::new(),
            })),
            instructions,
            root,
            db,
            harness,
        }
    }

    /// The root file references are from (#562): that of the worktree the
    /// call comes from, or outside git the project's.
    fn root_for(&self, s: &Store) -> PathBuf {
        let worktree = s.actor().worktree.as_ref();
        worktree.map_or_else(|| self.root.clone(), PathBuf::from)
    }

    /// Runs `f` on the store, in the conversation that makes the call and
    /// on the branch of the worktree it makes it from (#454). Writes read
    /// the branch again: it may have changed since the last call. Nothing
    /// once the client cancelled the call, and no write from the moment it
    /// does (#314).
    fn with<T>(
        &self,
        write: bool,
        f: impl FnOnce(&mut Store) -> nomd_core::Result<T>,
    ) -> Result<T, String> {
        // A panic in an earlier call poisoned the lock (#255): what it had
        // under way was rolled back as it unwound, so the state goes on.
        let mut guard = self.state.lock().unwrap_or_else(|poisoned| {
            self.state.clear_poison();
            poisoned.into_inner()
        });
        let state = &mut *guard;
        let err = |e: nomd_core::Error| e.to_string();
        // The store hears of a cancellation from now on (#314): one that
        // came while the call waited (for a judge, for this lock) stops it
        // here, before it reads or writes anything.
        let cancelled = CALL.try_with(|c| Arc::clone(&c.cancelled)).ok();
        state.store.set_interrupt(cancelled.clone());
        state.store.check_interrupt().map_err(err)?;
        // A newer nomd may have migrated the database under this server
        // (#165): nothing is read or written in a schema it does not know.
        state.store.check_version().map_err(|e| {
            format!("{e}. This MCP server is an older nomd than the database: restart it (/mcp) after installing the new nomd")
        })?;
        // A transaction an earlier call left open, its rollback failed, is
        // undone before this one reads anything (review of 55f359a): what
        // it wrote would be in what this call reads, shows and records as
        // read, and the next write would undo it.
        state.store.settle().map_err(err)?;
        // The conversation the call comes from, as nomd's PreToolUse hook
        // recorded it: its session (#254) and its subagent, if one made it
        // (#146). It holds after a /clear, when this process goes on in
        // another session and another conversation may have the newest.
        let origin = match CALL.try_with(|c| c.id.clone()).ok().flatten() {
            Some(call) => state.store.call_origin(&call).map_err(err)?,
            None => None,
        };
        let mut fresh = false;
        // Whichever way leads the call to its session, it goes in by
        // `State::enter`: one an MCP server opened makes this server one of
        // its owners (#644).
        let (agent, recorded) = match origin {
            Some(o) => {
                state.enter(Way::Found(o.session), self.harness)?;
                (o.agent, o.dir)
            }
            None => {
                let cwd = state.cwd.clone();
                state.go_to(&cwd, write, &mut fresh)?;
                let mut agent = None;
                match CALL.try_with(|c| c.session.clone()).ok().flatten() {
                    // Without the hook, the session the call names (#648,
                    // #644).
                    Some(ext) => {
                        state.enter(Way::Meta(&ext), self.harness)?;
                        agent = CALL.try_with(|c| c.agent.clone()).ok().flatten();
                    }
                    // Then the harness's session, while open. After a
                    // /clear it has ended, and the server guesses from its
                    // worktree among the sessions its harness's hooks
                    // opened (#644), where a new session opens: this
                    // server's own (#317).
                    None => {
                        let env = self.harness.session_from_env();
                        let entered = match env.as_deref() {
                            Some(ext) => state.enter(Way::Env(ext), self.harness)?,
                            None => None,
                        };
                        if entered.is_none() {
                            let (id, started) = state
                                .store
                                .join_or_start_session(self.harness.name())
                                .map_err(err)?;
                            if started {
                                state.own.insert(id, Own::Alone);
                                state.opened = true;
                            } else {
                                state.enter(Way::Found(id), self.harness)?;
                            }
                        }
                    }
                }
                (agent, None)
            }
        };
        state.store.set_agent(agent);
        // The compactions of the session waiting next to the database
        // (#449): taken here too, not left to nomd's PreToolUse hook
        // before the call, which may have failed (its failure blocks no
        // call), not run, or not be installed. What the call reads and
        // gives goes by the conversation's current context window, or the
        // call fails, saying why. This server's database is noted as one
        // the session works in (`session_dbs`): when the session has gone
        // where its hooks do not find it (up out of a nested repository
        // with a database of its own), the start after a compaction still
        // marks it here.
        if let Some(id) = state.store.actor().session_id {
            let ext = match &state.external {
                Some((known, ext)) if *known == id => Some(ext.clone()),
                _ => state
                    .store
                    .get_session(id)
                    .map_err(err)?
                    .and_then(|s| s.external_id),
            };
            if let Some(ext) = ext {
                crate::hook::take_compactions(&state.db, &mut state.store, Some(&ext))
                    .map_err(|e| format!("{e:#}"))?;
                state.external = Some((id, ext));
            }
        }
        // Where the call works (#454): this server stays in the folder it
        // started in, while the session goes to another worktree (`cd`,
        // EnterWorktree) or a subagent works in its own. The folder the
        // hook saw the call made from; without it, the worktree the
        // session's hooks last read HEAD in (#261); without either, the
        // server's own.
        let dir = match (recorded, state.store.actor().session_id) {
            (Some(d), _) => PathBuf::from(d),
            (None, Some(id)) => match state.store.hooks_worktree(id).map_err(err)? {
                Some(w) => PathBuf::from(w),
                None => state.cwd.clone(),
            },
            (None, None) => state.cwd.clone(),
        };
        state.go_to(&dir, write, &mut fresh)?;
        // Not the call's work: it is done whole, cancelled call or not.
        if std::mem::take(&mut state.opened) {
            state.store.set_interrupt(None);
            state.maintain();
            state.store.set_interrupt(cancelled);
        }
        let State { store, told, .. } = state;
        // When the call started, in its conversation: the session's log
        // records it once answered (#499), before what it gave and wrote.
        if let Some(session) = store.actor().session_id {
            let slot = CALL.try_with(|c| Arc::clone(&c.started)).ok();
            if let Some(slot) = slot {
                let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
                if slot.is_none() {
                    *slot = Some(Started {
                        session,
                        agent: store.actor().agent.clone(),
                        mark: store.call_mark().map_err(err)?,
                    });
                }
            }
        }
        // The instructions are in every conversation this server serves;
        // recorded once per conversation, at its first call (#103).
        let conv = store
            .actor()
            .session_id
            .map(|id| (id, store.actor().agent.clone()));
        if conv.is_some() && conv != *told {
            if !store.has_text(Piece::Instructions).map_err(err)? {
                store
                    .record_text(
                        "start",
                        Piece::Instructions,
                        Some("MCP instructions"),
                        self.instructions,
                        &nomd_core::context::DEFAULT_COUNTER,
                    )
                    .map_err(err)?;
            }
            *told = conv;
        }
        let out = f(store);
        store.set_interrupt(None);
        out.map_err(err)
    }

    /// Asks the relevance judge about what `ask` found (#97), outside the
    /// lock (seconds, #535): called between two [`Nomd::with`].
    fn judged(ask: nomd_core::Result<RelatedAsk>) -> nomd_core::Result<RelatedRead> {
        Ok(ask?.judge(crate::relevance::from_env().as_deref()))
    }

    /// The decisions and notes the work on an item needs (#97), as `claim`
    /// lists them, recorded as brought by `via`. The call stands when the
    /// judge or the lookup fails, and says so (#418).
    fn related(store: &mut Store, read: nomd_core::Result<RelatedRead>, via: &str) -> Related {
        let counter = &nomd_core::context::DEFAULT_COUNTER;
        Related::of(read.and_then(|read| store.give_related(read, via, counter)))
    }

    /// The answer of a call that claimed an item, `head`, then what `rest`
    /// adds once the judge read what is related, under the lock again. The
    /// claim is written by then: when the store cannot be used, the answer
    /// says so and stands.
    fn after_claim(
        &self,
        head: String,
        ask: nomd_core::Result<RelatedAsk>,
        rest: impl FnOnce(&mut Store, &str, nomd_core::Result<RelatedRead>) -> nomd_core::Result<String>,
    ) -> String {
        let read = Self::judged(ask);
        self.with(false, |s| rest(s, &head, read))
            .unwrap_or_else(|e| with_note(head.trim_end().to_owned(), Some(not_looked_up(&e))))
    }

    /// `text` with the note the CLI prints when a command trigger needs
    /// the hook on shell commands and it was not installed in `root`, the
    /// worktree the call comes from ([`Self::root_for`]): added now, or how
    /// to (#256, #708, [`crate::hook::ensure_shell_hook`]).
    fn with_hook_note(
        &self,
        text: String,
        root: &Path,
        triggers: &[nomd_core::RuleTrigger],
    ) -> String {
        match crate::hook::ensure_shell_hook(root, &self.db, triggers) {
            Some(note) => format!("{text}\n{note}"),
            None => text,
        }
    }

    /// The one-line hint `piece` (#221), the first time in this
    /// conversation; empty after that. One that could not be recorded is
    /// left out, the reason on stderr: the call's work stands without it.
    fn hint(store: &mut Store, piece: Piece, via: &str, text: &str) -> String {
        store
            .hint_once(piece, via, text, &nomd_core::context::DEFAULT_COUNTER)
            .unwrap_or_else(|e| {
                eprintln!("nomd: the hint of {via} was left out: {e}");
                None
            })
            .unwrap_or_default()
    }

    /// `text`, then `hint` on a line of its own if there is one.
    fn with_hint(text: String, hint: String) -> String {
        if hint.is_empty() {
            text
        } else {
            format!("{}\n{hint}", text.trim_end())
        }
    }

    fn holder(store: &Store) -> String {
        store.actor().holder()
    }
}

/// Why a call did not bring what is related to its item (#418).
fn not_looked_up(e: &dyn std::fmt::Display) -> String {
    format!(
        "the related decisions and notes could not be looked up, so there may be some (search \
         finds them): {e}"
    )
}

/// The decisions and notes related to an item, as a call brings them
/// ([`Nomd::related`]).
struct Related {
    /// The list; empty when there is none new.
    list: String,
    /// What went wrong (#418): the judge failed and the list is not
    /// filtered, or there is no list because the lookup failed.
    note: Option<String>,
    /// The lookup went to its end: an empty list means there is none.
    looked: bool,
}

impl Related {
    /// For a call that does not bring them.
    fn none() -> Self {
        Self {
            list: String::new(),
            note: None,
            looked: true,
        }
    }

    fn of(found: nomd_core::Result<nomd_core::context::Context>) -> Self {
        match found {
            Ok(c) => Self {
                list: c.text,
                note: c.judge_error.map(|e| {
                    format!("the relevance judge failed, so the related list was not filtered: {e}")
                }),
                looked: true,
            },
            Err(e) => Self {
                list: String::new(),
                note: Some(not_looked_up(&e)),
                looked: false,
            },
        }
    }

    /// The list, then the note on a line of its own.
    fn text(self) -> String {
        match self.note {
            Some(n) if self.list.is_empty() => format!("note: {n}"),
            note => with_note(self.list.trim_end().to_owned(), note),
        }
    }
}

/// A result line plus, when the semantic check did not run, why.
fn with_note(text: String, note: Option<String>) -> String {
    match note {
        Some(n) => format!("{text}\nnote: {n}"),
        None => text,
    }
}

// ------------------------------------------------------------- parameters

/// Agents sometimes send ids as text (`"12"`, `"#12"`); accept them.
mod flex {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Number(i64),
        Text(String),
    }

    fn parse<E: Error>(raw: Raw) -> Result<i64, E> {
        match raw {
            Raw::Number(n) => Ok(n),
            Raw::Text(s) => s
                .trim()
                .trim_start_matches('#')
                .parse()
                .map_err(|_| E::custom(format!("expected an item id (a number), got {s:?}"))),
        }
    }

    pub fn id<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        parse(Raw::deserialize(d)?)
    }

    pub fn opt_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
        Option::<Raw>::deserialize(d)?.map(parse).transpose()
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Ids {
        One(Raw),
        Many(Vec<Raw>),
    }

    /// A list of item ids, also given as one id or null.
    pub fn ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<i64>, D::Error> {
        match Option::<Ids>::deserialize(d)? {
            None => Ok(Vec::new()),
            Some(Ids::One(r)) => Ok(vec![parse(r)?]),
            Some(Ids::Many(v)) => v.into_iter().map(parse).collect(),
        }
    }

    /// A list of strings, also given as one string or null.
    pub fn strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
        Ok(match Option::<OneOrMany>::deserialize(d)? {
            None => Vec::new(),
            Some(OneOrMany::One(s)) => vec![s],
            Some(OneOrMany::Many(v)) => v,
        })
    }

    /// An alternative given as an object. A key it does not have is refused
    /// by name (#318).
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RawChoice {
        label: String,
        #[serde(default, alias = "description", alias = "means")]
        text: Option<String>,
        #[serde(default, alias = "defer", alias = "defers", alias = "waits")]
        wait: Option<Flag>,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum RawChoices {
        /// Read one by one ([`choice`]): an untagged enum would not say
        /// what is wrong in one.
        Many(Vec<serde_json::Value>),
        /// The list sent as JSON text, as models sometimes send arrays.
        Text(String),
    }

    /// A flag as models send it: true or false, or the word.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flag {
        Bool(bool),
        Text(String),
    }

    fn choice<E: Error>(raw: serde_json::Value) -> Result<nomd_core::Choice, E> {
        if let serde_json::Value::String(line) = &raw {
            return Ok(crate::choice_from_line(line));
        }
        let RawChoice { label, text, wait } =
            serde_json::from_value(raw).map_err(|e| E::custom(format!("in choices: {e}")))?;
        let c = nomd_core::Choice::new(
            label.trim(),
            text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()),
        );
        Ok(match wait {
            Some(Flag::Bool(true)) => c.waiting(),
            Some(Flag::Text(t)) if t.trim().eq_ignore_ascii_case("true") => c.waiting(),
            _ => c,
        })
    }

    /// The alternatives for the owner (#554): objects with a label and a
    /// text, or lines `label: text`; also the list as JSON text, or null.
    pub fn choices<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<nomd_core::Choice>, D::Error> {
        match Option::<RawChoices>::deserialize(d)? {
            None => Ok(Vec::new()),
            Some(RawChoices::Many(v)) => v.into_iter().map(choice).collect(),
            Some(RawChoices::Text(t)) => match serde_json::from_str::<Vec<serde_json::Value>>(&t) {
                Ok(v) => v.into_iter().map(choice).collect(),
                Err(_) => Ok(vec![crate::choice_from_line(&t)]),
            },
        }
    }
}

/// One alternative for the owner (#554), as the schema shows it.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct ChoiceParam {
    /// A short name, one line: what the owner picks.
    label: String,
    /// What it means or implies, one line.
    #[serde(default)]
    text: Option<String>,
    /// It only defers the item (wait, not now; #595): picked, the item is
    /// blocked with it as the reason, out of the to-do list until the owner
    /// releases it (their go-ahead, #664), instead of going back to work.
    #[serde(default)]
    wait: bool,
}

/// What an item already said before a write: title, body and resolution,
/// so that only new citations get a note (#239).
pub fn before_text(i: &nomd_core::Item) -> String {
    format!(
        "{}\n{}\n{}",
        i.title,
        i.body.as_deref().unwrap_or(""),
        i.resolution.as_deref().unwrap_or("")
    )
}

/// Applies `patch` to item `id` in one write (#253: a tag refused leaves
/// the fields as they were), and says what it did, as `via` names the
/// calls: `update_item` and `nomd update` (#378) answer alike. `updated
/// #N`, with the next due date when reviewed, or `#N: nothing changed`;
/// then, for an item the patch makes a decision, the note that an unknown
/// `NOMD_KIND_JUDGE` left it with no judge (#782) and the one on its question
/// to the owner, if it went to them, and the note on what a new title or
/// body cites with no link (#239). An item made a decision is checked
/// against the project objective as a new one is (#668, review of
/// aff91a9): `check` is what [`crate::similar::retype_check`] made of it,
/// `own` the agent's reading ([`crate::similar::retype`]). `edit` is what
/// the judge read of a decision whose title or body the patch changes
/// (#515, [`crate::similar::edited`]): what it contradicts comes in a note.
pub fn update(
    s: &mut Store,
    id: i64,
    patch: ItemPatch,
    check: Option<&crate::similar::Retype>,
    edit: Option<&crate::similar::Contradicted>,
    own: Option<&crate::similar::AgentReading>,
    via: Via,
) -> nomd_core::Result<String> {
    let text_changed = patch.title.is_some() || patch.body.is_some();
    let reviewed = patch.reviewed;
    let old = s.get_item(id)?;
    let before = format!("{}\n{}", old.title, old.body.unwrap_or_default());
    let (changed, asked) = crate::similar::retype(s, id, patch, check, own, via)?;
    if !changed {
        return Ok(format!("#{id}: nothing changed"));
    }
    let new = s.get_item(id)?;
    let head = match new.due.as_deref().filter(|_| reviewed) {
        Some(next) => format!("updated #{id}: reviewed, next due {next}"),
        None => format!("updated #{id}"),
    };
    let asked = crate::similar::Created { id, asked }.objective_note(via);
    let unchecked = check
        .map(crate::similar::Retype::unknown_judge)
        .unwrap_or_default();
    // A text that now cites #N with no link (#239).
    let note = if text_changed {
        let after = format!("{}\n{}", new.title, new.body.as_deref().unwrap_or_default());
        let named = edit
            .map(crate::similar::Contradicted::named)
            .unwrap_or_default();
        crate::similar::citation_note(id, &s.unlinked_citations(id, &after, &before)?, &named, via)
    } else {
        String::new()
    };
    let conflicts = edit
        .map(|e| e.notes(id, (&new.title, new.body.as_deref()), via))
        .unwrap_or_default();
    Ok(format!("{head}\n{unchecked}{asked}{conflicts}{note}")
        .trim_end()
        .to_owned())
}

/// The agent's own reading of a decision against the project objective
/// (#668, the owner's answer of 20/12/2026), as `create_item` and
/// `update_item` take it: what a decision with no judge needs, with the
/// version of the objective it is of (review of fab0c21) and, on an update
/// that makes an item a decision, the version of the item's text it read
/// (`item`, review of abed461). Empty values are none given.
fn agent_reading(
    objective: Option<&str>,
    version: Option<String>,
    item: Option<String>,
) -> Result<Option<crate::similar::AgentReading>, String> {
    let given = |v: Option<String>| v.filter(|v| !v.trim().is_empty());
    Ok(objective
        .filter(|o| !o.trim().is_empty())
        .map(str::parse::<crate::similar::OwnReading>)
        .transpose()?
        .map(|reading| crate::similar::AgentReading {
            reading,
            version: given(version),
            item: given(item),
        }))
}

/// The refusal of an update_item with no field to change (#379), naming
/// the ones it takes: the CLI's `nomd update` refuses the same call.
const NOTHING_TO_CHANGE: &str = "nothing to change: give title, body, kind, priority, \
    parent_id or clear_parent, permanent, add_tags, remove_tags, add_files, remove_files, \
    due, every or reviewed (the status changes by set_status)";

/// The parameters update_item does not have that agents send it, each with
/// where what it asks goes (#318). `tags` and `files` are not taken as
/// `add_tags` and `add_files`: they may mean the whole new list.
const NOT_IN_UPDATE: [(&str, &str); 5] = [
    ("status", "the status changes by set_status"),
    ("tags", TAGS_IN_UPDATE),
    ("tag", TAGS_IN_UPDATE),
    ("files", FILES_IN_UPDATE),
    ("file", FILES_IN_UPDATE),
];
const TAGS_IN_UPDATE: &str = "add_tags adds topics, remove_tags takes them off";
const FILES_IN_UPDATE: &str = "add_files adds references, remove_files takes them off";

/// Why a call to `tool` with `args` is refused before its parameters are
/// read: one of [`NOT_IN_UPDATE`]. Any other unknown parameter is refused
/// as they are read, with the names the tool takes.
fn misplaced(tool: &str, args: Option<&rmcp::model::JsonObject>) -> Option<String> {
    let args = args.filter(|_| tool == "update_item")?;
    let why: Vec<String> = NOT_IN_UPDATE
        .iter()
        .filter(|(name, _)| args.contains_key(*name))
        .map(|(name, instead)| format!("update_item has no `{name}`: {instead}"))
        .collect();
    (!why.is_empty()).then(|| format!("{}. Nothing was changed", why.join("; ")))
}

/// How many items a search brings unless asked, here and in `nomd search`.
pub const SEARCH_LIMIT: usize = 20;

/// The most a search brings, here and in `nomd search` (#380).
pub const SEARCH_MAX: usize = 100;

/// The search limit asked for, refused out of 1 to [`SEARCH_MAX`] (#380),
/// as `nomd search --limit` is: 0 answered `(no matches)`, read as nothing
/// recorded on the subject, and was 1 here; past the most, the answer was
/// cut to it with nothing said.
fn search_limit(limit: Option<usize>) -> Result<usize, String> {
    match limit.unwrap_or(SEARCH_LIMIT) {
        n @ 1..=SEARCH_MAX => Ok(n),
        n => Err(format!(
            "limit is 1 to {SEARCH_MAX} (default {SEARCH_LIMIT}), not {n}"
        )),
    }
}

/// An optional text left empty is not given (#315): models fill optional
/// fields with "", and the store reads an empty text as none. Checked
/// before deciding what a status change carries, so that an empty
/// `reason` does not send done down the wrong path.
pub fn given(text: Option<String>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty())
}

/// What `set_status` awaiting_owner says to do next (#554).
pub const OWNER_NEXT: &str = "Show the owner the question and the alternatives (in Claude Code, \
AskUserQuestion, with one option per alternative), then record the answer: set_status in_progress \
(or open) with choice, the letter they picked, and answer for what they added; answer alone for \
something else. One marked wait leaves the item blocked until their go-ahead (answer alone). They \
may also answer on nomd web, or with nomd answer.";

/// The owner's answer from `choice` (a letter) and `answer` (their
/// words), as set_status and `nomd answer` take them.
pub fn owner_answer(
    choice: Option<&str>,
    answer: Option<String>,
) -> nomd_core::Result<nomd_core::OwnerAnswer> {
    match (choice, answer) {
        (Some(c), more) => match nomd_core::Choice::index(c) {
            Some(i) => Ok(nomd_core::OwnerAnswer::Choice(i, more)),
            None => Err(nomd_core::Error::Invalid(format!(
                "choice is the letter of an alternative (a, b, ...), not {c:?}"
            ))),
        },
        (None, Some(text)) => Ok(nomd_core::OwnerAnswer::Other(text)),
        (None, None) => Err(nomd_core::Error::Invalid(
            "the owner's answer is a choice (a letter) or their words in answer".into(),
        )),
    }
}

/// What recording the owner's answer did, in one or two lines.
pub fn answered_line(id: i64, given: &nomd_core::OwnerAnswer, r: &nomd_core::Answered) -> String {
    let mut line = match given {
        nomd_core::OwnerAnswer::Choice(i, _) if r.status == Status::Blocked => format!(
            "#{id} -> blocked: the owner chose {}, to wait; it stays out of the to-do list until \
             they release it (their go-ahead: answer alone, nomd answer --release or nomd web)",
            nomd_core::Choice::letter(*i)
        ),
        nomd_core::OwnerAnswer::Choice(i, _) => format!(
            "#{id} -> {}: the owner chose {}",
            r.status,
            nomd_core::Choice::letter(*i)
        ),
        nomd_core::OwnerAnswer::Other(_) => format!(
            "#{id} -> {}: the owner wants something else (in its body); make the proposal \
             again with it",
            r.status
        ),
        nomd_core::OwnerAnswer::Release(_) => format!(
            "#{id} -> {}: released by the owner, who had told it to wait (the release is in its \
             body)",
            r.status
        ),
    };
    if !r.waiting.is_empty() {
        let ids: Vec<String> = r.waiting.iter().map(|n| format!("#{n}")).collect();
        line.push_str(&format!(
            "\nwaiting on it: {} (they start once #{id} is done)",
            ids.join(", ")
        ));
    }
    line
}

/// What became of item `id`, in review, after a status change to `to`
/// other than done or awaiting_owner (#553). Returned (in_progress or
/// open), where it went: back in progress to the conversation that
/// submitted it, or open, in the to-do list, or out of it while it waits
/// on another item: while any task, bug or debt, neither done nor
/// discarded, blocks it or is under it, as the to-do list reads it. Said
/// that way, not as the ways the wait ends: the list reads the links,
/// parents, kinds and statuses as they are now, all at once, so an item
/// that both blocks it and is under it still holds it with one of the
/// two relations left, but only while it is a task, bug or debt, neither
/// done nor discarded; done, discarded, or made a decision or note, it no
/// longer holds it, both relations intact.
/// Only where it went: never that start takes it, which start without an
/// id does only as the first of the list, within the worktree's focus.
/// Open, waiting or not, it says the focus of each worktree that leaves
/// it out, this one first ([`Store::focus_leaving_out`]): `todo` and
/// `start` without an id there do not see it. Waiting, also that they
/// leave it out even once the wait ends, and that `todo` with all topics,
/// which only lifts the focus, lists it in the to-do list only then.
/// Discarded, only that: it is not returned, and nothing takes it again
/// (#625).
pub fn returned_line(s: &Store, id: i64, to: Status) -> nomd_core::Result<String> {
    let i = s.get_item(id)?;
    if !matches!(to, Status::InProgress | Status::Open) {
        return Ok(format!("#{id} -> {}", i.status));
    }
    if let (Status::InProgress, Some(h)) = (&i.status, &i.claimed_by) {
        return Ok(format!(
            "#{id} returned from review -> in_progress, claimed by {h}"
        ));
    }
    // Out of the to-do list while the list sees it waiting: the condition
    // the list reads, not the ways it ends (#625).
    if let Some(why) = s.waiting_reason(id)? {
        return Ok(format!(
            "#{id} returned from review -> {}: {why}, so it stays out of the to-do list while \
             any task, bug or debt, neither done nor discarded, blocks it or is under it{}",
            i.status,
            out_of_focus(s, id, true)?
        ));
    }
    let who = if to == Status::Open {
        String::new()
    } else {
        match s.review_submitter(id)?.as_deref() {
            // A subagent's work goes to the list, not to its session (#625).
            Some(b) if b.contains('/') => format!(" (a subagent submitted it, {b})"),
            Some(_) => " (the conversation that submitted it is over)".to_owned(),
            None => " (submitted outside a conversation)".to_owned(),
        }
    };
    Ok(format!(
        "#{id} returned from review -> {}: in the to-do list{who}{}",
        i.status,
        out_of_focus(s, id, false)?
    ))
}

/// The priority work just returned from review has (#659), said after
/// [`returned_line`]: `\npriority P1 -> P3, that of what is left`, or
/// `\npriority P2 kept for what is left` when it stayed, and who decided
/// it (#691): nothing more when it was given with the return, `: Jev's
/// pick (0.72)` for Jev's, and why when no one decided (no judge, its
/// failure), with the call that changes it, item `id`'s, as `via` makes
/// it. From the values the return wrote, `p`: read again, the item may
/// have a priority another write gave it since.
pub fn priority_line(p: &ReturnedPriority, id: i64, via: Via) -> String {
    let said = if p.before == p.given {
        format!("\npriority P{} kept for what is left", p.given)
    } else {
        format!(
            "\npriority P{} -> P{}, that of what is left",
            p.before, p.given
        )
    };
    match &p.by {
        None | Some(PriorityBy::Given) | Some(PriorityBy::Kept(None)) => said,
        Some(PriorityBy::Jev(probability)) => format!("{said}: Jev's pick ({probability:.2})"),
        Some(PriorityBy::Kept(Some(why))) => {
            format!(
                "{said}: {why}; if what is left calls for another, {}",
                set_priority(id, via)
            )
        }
    }
}

/// The call that changes item `id`'s priority, as `via` makes it.
fn set_priority(id: i64, via: Via) -> String {
    match via {
        Via::Mcp => "update_item with priority".to_owned(),
        Via::Cli => format!("nomd update {id} --priority N"),
    }
}

/// What `start` says of work returned from review (#659), after its first
/// line: the priority the return left, the one before it when the review
/// changed it, the one now when it changed since, and to reassess it,
/// since what was urgent is often what was fixed. Jev's pick (#691) is
/// said as such, with no reminder: the owner asked for Jev to decide it
/// because agents did not act on the reminder. Empty for work not returned
/// (no `review_note`).
pub fn returned_start_line(s: &Store, id: i64, via: Via) -> nomd_core::Result<String> {
    let i = s.get_item(id)?;
    if i.review_note.is_none() {
        return Ok(String::new());
    }
    let set = set_priority(id, via);
    let now = i.priority;
    let p = s.returned_priority(id)?.unwrap_or(ReturnedPriority {
        before: now,
        given: now,
        by: None,
    });
    let given = p.given;
    let since = if now == given {
        String::new()
    } else {
        format!(", P{now} now")
    };
    if let Some(PriorityBy::Jev(probability)) = p.by {
        let before = if p.before == given {
            "its priority before the review".to_owned()
        } else {
            format!("P{} before the review", p.before)
        };
        return Ok(format!(
            "returned from review at P{given}, Jev's pick for what is left ({probability:.2}), \
             {before}{since}\n"
        ));
    }
    if p.before == given && now == given {
        return Ok(format!(
            "returned from review at P{given}, its priority before the review: what was urgent \
             may be what was fixed, and what is left worth less. Reassess it ({set})\n"
        ));
    }
    let before = if p.before == given {
        "its priority before the review".to_owned()
    } else {
        format!("P{} before the review", p.before)
    };
    Ok(format!(
        "returned from review at P{given}, {before}{since}: reassess it if what is left calls \
         for another ({set})\n"
    ))
}

/// Where the to-do list leaves item `id` out (#625): `, but outside the
/// focus of this worktree (cli) and of worktree <root> (web), where ...`,
/// the worktrees whose focus has none of its topics; empty when none.
/// For an item that `waits` (`, and outside ...`), that the focus leaves
/// it out even once the wait ends, and that without it (`todo` with all
/// topics) it is in the list only then: lifting the focus does not lift
/// the wait.
fn out_of_focus(s: &Store, id: i64, waits: bool) -> nomd_core::Result<String> {
    let out = s.focus_leaving_out(id)?;
    if out.is_empty() {
        return Ok(String::new());
    }
    let each: Vec<String> = out
        .iter()
        .map(|(root, topics)| match root {
            None => format!("this worktree ({})", topics.join(", ")),
            Some(r) => format!("worktree {r} ({})", topics.join(", ")),
        })
        .collect();
    let each = each.join(" and of ");
    Ok(if waits {
        format!(
            ", and outside the focus of {each}, where todo and start without an id leave it out \
             even once the wait ends (todo with all topics lists it in the to-do list only once \
             the wait ends)"
        )
    } else {
        format!(
            ", but outside the focus of {each}, where todo and start without an id leave it out \
             (todo with all topics lists it)"
        )
    })
}

/// What closing a piece of work leaves to remember (#236): notes or why
/// there are none, never both.
pub fn kept(notes: Vec<i64>, no_notes: Option<String>) -> nomd_core::Result<Option<Kept>> {
    match (notes.is_empty(), no_notes) {
        (true, None) => Ok(None),
        (false, None) => Ok(Some(Kept::Notes(notes))),
        (true, Some(why)) => Ok(Some(Kept::Nothing(why))),
        (false, Some(_)) => Err(nomd_core::Error::Invalid(
            "notes or no_notes, not both: with notes recorded, there is something to keep".into(),
        )),
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateItem {
    /// One of: task, debt, decision, note, bug. Default: task.
    #[serde(default)]
    kind: Option<String>,
    /// One line: the details go in the body.
    title: String,
    /// Details: context, acceptance criteria, what was tried, why.
    #[serde(default, alias = "description")]
    body: Option<String>,
    /// 0 (most urgent) to 4. Default: 2.
    #[serde(default)]
    priority: Option<u8>,
    /// Parent item id (for subtasks).
    #[serde(default, deserialize_with = "flex::opt_id")]
    parent_id: Option<i64>,
    /// Repository-relative paths this item is about.
    #[serde(default, alias = "file", deserialize_with = "flex::strings")]
    files: Vec<String>,
    /// Topics of the project (list_topics), one to three.
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// Keep the item even if the current branch is discarded (lessons learned).
    #[serde(default)]
    permanent: bool,
    /// Due date, YYYY-MM-DD: the start of a session warns when it is near or past.
    #[serde(default)]
    due: Option<String>,
    /// Recurring: days the due date moves when reviewed (needs due).
    #[serde(default)]
    every: Option<i64>,
    /// Items the judge read as the same thing that, looked at, are not
    /// (the ids its refusal named): create it anyway.
    #[serde(default, deserialize_with = "flex::ids")]
    not_same_as: Vec<i64>,
    /// A decision: your own reading of it against the project objective,
    /// agrees or diverges, with objective_version. Required when no judge
    /// runs and the project has an objective (the refusal says so, with
    /// the objective); diverges creates it with a question to the owner (a
    /// task awaiting_owner), with a judge too.
    #[serde(default)]
    objective: Option<String>,
    /// With objective: the version of the objective you read it against,
    /// as the start of the session, todo or the refusal shows it ("Objective,
    /// version ..."). A reading of another version (the objective changed
    /// since) is refused, with the objective as it is now.
    #[serde(default)]
    objective_version: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateItem {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// New title, one line.
    #[serde(default)]
    title: Option<String>,
    /// New body; an empty string clears it.
    #[serde(default, alias = "description")]
    body: Option<String>,
    /// One of: task, debt, decision, note, bug.
    #[serde(default)]
    kind: Option<String>,
    /// 0 (most urgent) to 4.
    #[serde(default)]
    priority: Option<u8>,
    /// New parent id. Use clear_parent to remove the parent.
    #[serde(default, deserialize_with = "flex::opt_id")]
    parent_id: Option<i64>,
    #[serde(default)]
    clear_parent: bool,
    #[serde(default)]
    permanent: Option<bool>,
    /// Repository-relative paths to add as references.
    #[serde(default)]
    add_files: Vec<String>,
    /// File references to take off (applied before add_files), spelled as
    /// show lists them.
    #[serde(default)]
    remove_files: Vec<String>,
    /// Topics of the project (list_topics); an item has one to three.
    #[serde(default)]
    add_tags: Vec<String>,
    /// Tags to take off (applied before add_tags): to retag an item, or to
    /// drop a tag that is not a topic.
    #[serde(default)]
    remove_tags: Vec<String>,
    /// Due date, YYYY-MM-DD; an empty string clears it (and its period).
    #[serde(default)]
    due: Option<String>,
    /// Recurring: days the due date moves when reviewed; 0 makes it a one-off.
    #[serde(default)]
    every: Option<i64>,
    /// A recurring item was reviewed: its due date moves on by its period
    /// (past today). Not with due or every; the other fields given (the
    /// body with what the review found) go in the same write.
    #[serde(default)]
    reviewed: bool,
    /// Making an item a decision (kind decision): your own reading of it
    /// against the project objective, agrees or diverges, with
    /// objective_version and item_version, as create_item takes it.
    /// Required when no judge runs and the project has an objective (the
    /// refusal says so, with the objective and the item's text); diverges
    /// makes it a decision with a question to the owner (a task
    /// awaiting_owner), with a judge too.
    #[serde(default)]
    objective: Option<String>,
    /// With objective: the version of the objective you read it against.
    #[serde(default)]
    objective_version: Option<String>,
    /// With objective: the version of the item's title and body you read
    /// (as the update leaves them), which the refusal shows with the
    /// text. A reading of a text another write changed since is refused,
    /// with the text as it is now.
    #[serde(default)]
    item_version: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetStatus {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// One of: open, in_progress, review, awaiting_owner, blocked, done,
    /// discarded.
    status: String,
    /// One line. Required for blocked: what the item waits on outside the
    /// tracker (blocking by another item is a `blocks` link instead). For
    /// awaiting_owner: the question for the owner. Returning work from review
    /// (in_progress or open): what the review found missing. Optional for
    /// discarded: why.
    #[serde(default)]
    reason: Option<String>,
    /// Returning work from review (in_progress or open), 0 (most urgent) to
    /// 4: the priority of what is left, yours. Without it Jev picks it from
    /// what is missing in reason, and with no judge the current one stays.
    /// The urgent part is often fixed and what is missing worth less (or
    /// more). Recorded in the history with the return, and who decided it.
    /// Or, what is left being a piece apart: approve it (done) and record
    /// the rest as a debt with its own priority (create_item, linked).
    #[serde(default)]
    priority: Option<u8>,
    /// Required for done and review on a task, bug or debt: what was done,
    /// fixed or implemented, with commits and files. Kept as the item's
    /// resolution, which show prints under a `Done:` line. Approving work in
    /// review (done): what the review checked.
    #[serde(default)]
    summary: Option<String>,
    /// With done or review on a task, bug or debt, this or no_notes is
    /// required: the notes recorded from this work (create_item with kind
    /// note), each a finding worth keeping once it closes (a measurement, how
    /// something behaved, the cause of a defect, a reference, a limit met).
    /// They are linked to it as related.
    #[serde(
        default,
        alias = "note",
        alias = "note_ids",
        deserialize_with = "flex::ids"
    )]
    notes: Vec<i64>,
    /// With done or review on a task, bug or debt, instead of notes: why
    /// nothing in this work is worth keeping once it closes.
    #[serde(default)]
    no_notes: Option<String>,
    /// Required for awaiting_owner: the alternatives the owner picks from, two
    /// to eight, in order (shown as a, b, ...): each a short label and what it
    /// means. One that only defers the item (wait, not now) is marked wait:
    /// picked, the item is blocked with it as the reason, out of the to-do
    /// list.
    #[serde(default, deserialize_with = "flex::choices")]
    #[schemars(with = "Vec<ChoiceParam>")]
    choices: Vec<nomd_core::Choice>,
    /// Recording the owner's answer to an item awaiting_owner, with status
    /// in_progress (this conversation takes the work) or open (back to the
    /// to-do list): the letter of the alternative they picked (a, b, ...).
    /// One marked wait leaves the item blocked instead, until their go-ahead
    /// (answer alone).
    #[serde(default)]
    choice: Option<String>,
    /// Recording the owner's answer, in their words: with choice, what they
    /// added; alone, what they want instead of the alternatives (the proposal
    /// is made again with it). Alone on an item the owner told to wait
    /// (blocked by an alternative marked wait): their go-ahead, which sends
    /// it back to work.
    #[serde(default)]
    answer: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Start {
    /// The item to start; default: the first of the to-do list.
    #[serde(
        default,
        alias = "item",
        alias = "item_id",
        deserialize_with = "flex::opt_id"
    )]
    id: Option<i64>,
    /// Take work in review to review it instead (the item given, or the first
    /// in review that this conversation did not submit): approve it with
    /// set_status done and a summary of what you checked, or return it with
    /// set_status in_progress and what is missing in reason.
    #[serde(default)]
    review: bool,
    /// Without id: only items with any of these topics (or their aliases),
    /// as todo takes them, whatever the worktree's focus; with review, only
    /// work in review of them.
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// With tags: only items with every topic given (without tags it
    /// changes nothing).
    #[serde(default)]
    all_tags: bool,
    /// Without id or review: ignore the worktree's focus (`nomd focus`),
    /// which otherwise keeps only its topics' items. tags already pass over
    /// the focus: with them it changes nothing.
    #[serde(default)]
    all_topics: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Link {
    /// Source item: `src <kind> dst`.
    #[serde(deserialize_with = "flex::id")]
    src: i64,
    /// One of: blocks, related, supersedes, duplicates.
    kind: String,
    #[serde(deserialize_with = "flex::id")]
    dst: i64,
    /// Remove the link instead of creating it.
    #[serde(default)]
    remove: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// Release this session's claim instead of taking one.
    #[serde(default)]
    release: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Todo {
    /// Only the next N to-do items, most urgent first; a line says how
    /// many more there are. Default: all. The brief, the handoffs and the
    /// open sessions always come whole.
    #[serde(default, alias = "n", alias = "count")]
    limit: Option<usize>,
    /// Only items with any of these topics (or their aliases).
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// With tags: only items with every topic given (without tags it
    /// changes nothing).
    #[serde(default)]
    all_tags: bool,
    /// Ignore the worktree's focus (`nomd focus`), which otherwise keeps
    /// only its topics' items. tags already pass over the focus: with them
    /// it changes nothing.
    #[serde(default)]
    all_topics: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListItems {
    /// Filter by status (open, in_progress, review, awaiting_owner, blocked, done,
    /// discarded). Default: not closed.
    #[serde(default)]
    status: Vec<String>,
    /// Filter by kind (task, debt, decision, note, bug).
    #[serde(default)]
    kind: Vec<String>,
    /// Topics (or their aliases): items with any of them.
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// With tags: only items with every topic given.
    #[serde(default)]
    all_tags: bool,
    /// How many items at most, most urgent first. Default: 100; 0 lists all.
    #[serde(default, alias = "n", alias = "count")]
    limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateTopic {
    /// Short name; written as a slug (lowercase, no accents, words joined by '-').
    name: String,
    /// What belongs under this topic, with its synonyms (they help catch duplicates).
    description: String,
    /// Other names for the same topic: a tag written with one is stored as the topic.
    #[serde(default)]
    aliases: Vec<String>,
    /// Only when a previous call said the topic is close to existing ones:
    /// for each of them, why this one is different.
    #[serde(default)]
    distinct_from: std::collections::BTreeMap<String, String>,
    /// topics_version from your last list_topics: proof you read the current list.
    #[serde(default)]
    seen_version: Option<i64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateTopic {
    name: String,
    /// New description (needs seen_version, and distinct_from if it becomes
    /// close to another topic).
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    add_aliases: Vec<String>,
    #[serde(default)]
    remove_aliases: Vec<String>,
    #[serde(default)]
    distinct_from: std::collections::BTreeMap<String, String>,
    /// topics_version from your last list_topics: required with description.
    #[serde(default)]
    seen_version: Option<i64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeTopic {
    /// Topic that goes away (it becomes an alias of `into`).
    from: String,
    /// Topic that stays and gets its items.
    into: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Search {
    /// Free text (accents and plurals don't matter). `word*` = prefix,
    /// "quoted phrase" = required, in order.
    query: String,
    /// 1 to 100. Default: 20.
    #[serde(default)]
    limit: Option<usize>,
    /// Only items with any of these topics (or their aliases).
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// With tags: only items with every topic given.
    #[serde(default)]
    all_tags: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MdRead {
    /// The archived file (md #N). Without it: the list of archived files
    /// and how to convert them.
    #[serde(default, deserialize_with = "flex::opt_id")]
    id: Option<i64>,
    /// Which part, from 1. Default: 1. Refused out of the inventory's order.
    #[serde(default)]
    part: Option<i64>,
    /// With id: only the outline of its headings and its opening, to
    /// classify it (`md_classify`); nothing counts as read.
    #[serde(default)]
    skim: bool,
    /// With id: convert it here though another session holds it, one that
    /// stopped halfway.
    #[serde(default)]
    take_over: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MdClassify {
    #[serde(deserialize_with = "flex::id")]
    id: i64,
    /// The file's main subject: rules (standing instructions for the
    /// agent), decisions (choices, findings, notes), todo (tasks, bugs,
    /// debts, next steps) or other.
    category: String,
    /// One line: what the file does.
    summary: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MdDone {
    #[serde(deserialize_with = "flex::id")]
    id: i64,
    /// One line: what the file became (rules, items #40-#52, the brief...).
    /// With keep: why it goes back; the note of what it became stays.
    #[serde(default)]
    note: Option<String>,
    /// Only when the user asks for the file back: put it back where it was,
    /// in the worktree it was archived from. Files stay archived otherwise.
    #[serde(default)]
    keep: bool,
    /// Close it even with parts not read, or read by other conversations.
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Show {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// Add the history: every change with when, branch, session, and the
    /// value before and after (values over 160 characters cut). Off by
    /// default: the item comes without it.
    #[serde(default)]
    history: bool,
    /// The history with every value whole (an edited body, before and
    /// after). Implies `history`.
    #[serde(default)]
    full_history: bool,
    /// The whole item even if this conversation already has it. By default,
    /// an item already shown or injected since the last compaction or /clear
    /// comes as only what changed since, or a line saying nothing did.
    #[serde(default)]
    full: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordSession {
    /// What this session did, decided and left unfinished.
    summary: String,
    /// The concrete next step for whoever continues.
    next_step: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CloseHandoff {
    /// The session whose handoff is done with (the number after "session").
    #[serde(alias = "session", alias = "session_id", deserialize_with = "flex::id")]
    id: i64,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetBrief {
    /// The whole brief (replaces the current one; empty clears it): what the
    /// project is, its stack and where things are. At most 2000 characters.
    text: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetObjective {
    /// The whole objective (replaces the current one; empty clears it):
    /// where the project wants to go, its mission. At most 1000 characters.
    text: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListRules {
    #[serde(default)]
    include_inactive: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateRule {
    /// The instruction, as it should be read by an agent.
    text: String,
    /// `project` (default), `global`, or a path glob such as `src/parser/**`.
    #[serde(default)]
    scope: Option<String>,
    /// Inject at the start of every session, whatever the request.
    #[serde(default)]
    always: bool,
    /// Words or phrases of the owner's message that bring the rule,
    /// matched by their stems ("release" also takes "releases").
    #[serde(default)]
    when: Vec<String>,
    /// Patterns of the shell command that bring the rule before it runs,
    /// `*` any characters: "git tag*", "gh release*". Each is matched with
    /// every command of a line on its own: no `&`, `|`, `;`, braces or
    /// parentheses.
    #[serde(default)]
    when_command: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateRule {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// The whole new text.
    #[serde(default)]
    text: Option<String>,
    /// `project`, `global`, or a path glob such as `src/parser/**`.
    #[serde(default)]
    scope: Option<String>,
    /// Inject at the start of every session, or no longer.
    #[serde(default)]
    always: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetRuleTriggers {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// Words or phrases of the owner's message, matched by their stems.
    #[serde(default)]
    when: Vec<String>,
    /// Patterns of the shell command, `*` any characters, each matched
    /// with every command of a line on its own.
    #[serde(default)]
    when_command: Vec<String>,
}

/// `text`, with the note that the words of `always` rule `id` change
/// nothing (#604) when it has any.
fn with_words_note(s: &Store, id: i64, text: String) -> nomd_core::Result<String> {
    Ok(match s.unused_words_note(id)? {
        Some(note) => format!("{text}\n{note}"),
        None => text,
    })
}

/// The triggers of `when` (words) and `when_command` (commands) (#202).
fn rule_triggers(when: &[String], when_command: &[String]) -> Vec<nomd_core::RuleTrigger> {
    use nomd_core::RuleTrigger;
    when.iter()
        .map(|w| RuleTrigger::Words(w.trim().to_owned()))
        .chain(
            when_command
                .iter()
                .map(|c| RuleTrigger::Command(c.trim().to_owned())),
        )
        .collect()
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetRuleActive {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    active: bool,
}

// ------------------------------------------------------------------ tools

#[tool_router]
impl Nomd {
    #[tool(
        description = "Create an item: task, debt (tech debt), decision, note or bug. Search first: an item of the same kind already about the subject is complemented (update_item), not recorded twice. A judge checks it: when it reads the item as the same thing as one already recorded, it is not created and the answer shows that one, with the start of its body (not_same_as overrides, after comparing the two). After creating, it may read it otherwise and say so in a note: another kind, another item inside it (a decision in a task, a bug in a note) to record apart, its main topic missing from tags, or items it bears on or cites as #N with no link, with the link to make; a decision or a note also gets the decisions, notes and rules it diverges from or contradicts, with what to do. The agent decides; but a decision read as diverging from the project objective goes to the owner, as a task awaiting_owner. With no judge, a decision while the project has an objective takes your own reading of it in objective (agrees or diverges), with objective_version: the version of the objective you read.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn create_item(&self, Parameters(p): Parameters<CreateItem>) -> ToolResult {
        let kind = match &p.kind {
            Some(k) => parse::<Kind>(k)?,
            None => Kind::Task,
        };
        let own = agent_reading(p.objective.as_deref(), p.objective_version, None)?;
        let mut new = NewItem::new(kind, p.title);
        new.body = p.body;
        new.priority = p.priority.unwrap_or(2);
        new.parent_id = p.parent_id;
        new.permanent = p.permanent;
        new.tags = p.tags;
        new.due = p.due.filter(|d| !d.trim().is_empty());
        new.every = p.every;
        let (title, body) = (new.title.clone(), new.body.clone());
        // Already recorded? (#237) And a second opinion on the kind and the
        // topic (#231, #238). What they need under the lock, the judges
        // outside it. The item is checked first (#245): the judges get the
        // title and the body, and a secret in them is refused before it
        // leaves the machine, as invalid input is before a call.
        let ask = crate::similar::New {
            kind,
            title: &title,
            body: body.as_deref(),
        };
        let judge = crate::similar::from_env();
        let (candidates, topics) = self.with(false, |s| {
            let root = self.root_for(s);
            new.refs = p
                .files
                .iter()
                .map(|f| (RefKind::File, nomd_core::import::file_ref(&root, None, f)))
                .collect();
            s.check_new_item(&new)?;
            let candidates = judge
                .as_ref()
                .map(|_| crate::similar::candidates(s, &ask, None))
                .transpose()?;
            Ok((candidates, crate::kind_judge::topics(s)?))
        })?;
        let mut read = candidates.as_ref().and_then(|c| c.objective_given(kind));
        // Both judges at once, before the item exists (#314, the owner's
        // answer of 14/12/2026): a call cancelled while they read creates
        // nothing, and the creation waits for the slower, not for both.
        let second = crate::kind_judge::from_env();
        let reading_ask = crate::kind_judge::Ask {
            kind,
            title: &title,
            body: body.as_deref(),
            topics: &topics,
        };
        let judged = |c| {
            judge
                .as_deref()
                .zip(c)
                .map(|(judge, c)| crate::similar::judge(judge, &ask, c))
        };
        let (mut checked, reading) =
            crate::kind_judge::alongside(second.as_deref(), &reading_ask, || judged(candidates));
        let text = format!("{title}\n{}", body.as_deref().unwrap_or(""));
        let mut readings = 1;
        let ((created, tags, cited, rounds), found, warn) = loop {
            let mut warn = String::new();
            let mut found = crate::similar::Found::default();
            match checked {
                Some(Ok(f)) => {
                    if let Some(no) = f.refusal(&p.not_same_as, Via::Mcp) {
                        return Err(no);
                    }
                    found = f;
                }
                // A decision that diverges from the objective is the owner's to
                // settle (#668): one the judge could not read against it is not
                // recorded.
                Some(Err(e)) if matches!(read, Some(Some(_))) => {
                    return Err(crate::similar::objective_not_run(
                        &e,
                        crate::similar::Act::Create,
                    ));
                }
                Some(Err(e)) => warn = crate::similar::not_run(kind, &e),
                None => warn = crate::similar::unknown_judge(kind),
            }
            let written = self.with(true, |s| {
                // A decision that diverges from the objective goes to the
                // owner in the same write (#668).
                let created = match crate::similar::create_checked(
                    s,
                    new.clone(),
                    &found,
                    read.as_ref().map(|r| r.as_deref()),
                    own.as_ref(),
                    Via::Mcp,
                )? {
                    Checked::Created(created) => created,
                    Checked::Missed(items) => return Ok(Err(items)),
                };
                let id = created.id;
                // A subagent while a review round is open (#431): if this is a
                // finding of the round, it belongs there.
                let rounds = if s.actor().agent.is_some() {
                    s.open_rounds()?
                } else {
                    Vec::new()
                };
                Ok(Ok((
                    created,
                    s.show(id)?.tags,
                    s.unlinked_citations(id, &text, "")?,
                    rounds,
                )))
            })?;
            match written {
                Ok(w) => break (w, found, warn),
                Err(items) if readings == crate::similar::READINGS => {
                    return Err(crate::similar::missed_each_time(&items));
                }
                // Recorded while the judge read this one, by another call or
                // another process (#617): read again, with it.
                Err(_) => {
                    let c = self.with(false, |s| crate::similar::candidates(s, &ask, None))?;
                    read = c.objective_given(kind);
                    checked = judged(Some(c));
                    readings += 1;
                }
            }
        };
        let id = created.id;
        let rounds: String = rounds
            .iter()
            .map(|r| {
                format!(
                    "\nReview round {} (for #{}) is open: if #{id} is a finding of that round, \
                     discard it (set_status discarded) and add it to the round instead: `nomd \
                     round add {}`. The round's findings become items only when promoted.",
                    r.id, r.item_id, r.id
                )
            })
            .collect();
        // The question to the owner first (#668), then what a decision
        // contradicts (#494), then what it bears on.
        let links = format!(
            "{}{}{}{}",
            created.objective_note(Via::Mcp),
            found.conflicts(id, Via::Mcp),
            found.links(id, Via::Mcp),
            crate::similar::citation_note(id, &cited, &found.suggested(), Via::Mcp)
        );
        let note = crate::kind_judge::second_opinion(&reading, id, kind, &tags, Via::Mcp);
        Ok(format!("created #{id}\n{warn}{links}{note}{rounds}")
            .trim_end()
            .to_owned())
    }

    #[tool(
        description = "Change fields of an item (due date and period included), add or remove file references, add or remove tags; or mark a recurring item reviewed, which moves its due date on (the other fields given, such as the body with what the review found, go in the same write). A title or body that now cites #N with no link gets the link suggested, and a decision whose title or body changes gets the decisions, notes and rules it now diverges from or contradicts, as a new one does. An item made a decision is checked against the project objective as a new decision is: read as diverging, it goes to the owner as a task awaiting_owner; with no judge, it takes your own reading in objective (agrees or diverges), with objective_version and item_version (the version of the item's title and body you read, which the refusal shows).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn update_item(&self, Parameters(p): Parameters<UpdateItem>) -> ToolResult {
        let own = agent_reading(p.objective.as_deref(), p.objective_version, p.item_version)?;
        let kind = p.kind.as_deref().map(parse::<Kind>).transpose()?;
        let parent_id = match (p.clear_parent, p.parent_id) {
            (true, Some(_)) => return Err("use either parent_id or clear_parent".into()),
            (true, None) => Some(None),
            (false, p) => p.map(Some),
        };
        let mut patch = ItemPatch {
            kind,
            title: p.title,
            body: p.body.map(|b| Some(b).filter(|b| !b.trim().is_empty())),
            priority: p.priority,
            parent_id,
            permanent: p.permanent,
            due: p.due.map(|d| Some(d).filter(|d| !d.trim().is_empty())),
            every: p.every.map(|n| Some(n).filter(|n| *n != 0)),
            // With the other fields, in the same write (#316): what the
            // review found is not dropped.
            reviewed: p.reviewed,
            remove_refs: p
                .remove_files
                .into_iter()
                .map(|f| (RefKind::File, f))
                .collect(),
            add_refs: p
                .add_files
                .into_iter()
                .map(|f| (RefKind::File, f))
                .collect(),
            remove_tags: p.remove_tags,
            add_tags: p.add_tags,
        };
        // A call with nothing to change is a field forgotten, and `nothing
        // changed` would read as the item already being so (#379).
        if patch.is_empty() {
            return Err(NOTHING_TO_CHANGE.into());
        }
        // An item made a decision is checked against the objective as a
        // new one is (#668, review of aff91a9): what the check reads under
        // the lock, the judge outside it.
        // And an edited decision is asked what it contradicts (#515).
        let judge = crate::similar::from_env();
        let (retyped, edited) = self.with(false, |s| {
            s.place_files(p.id, &mut patch, &self.root_for(s), None)?;
            crate::similar::before_update(s, p.id, &patch, judge.is_some())
        })?;
        let check = retyped
            .map(|r| crate::similar::retype_check(judge.as_deref(), r))
            .transpose()?;
        let edit = edited.map(|e| e.read(judge.as_deref()));
        self.with(true, |s| {
            update(
                s,
                p.id,
                patch,
                check.as_ref(),
                edit.as_ref(),
                own.as_ref(),
                Via::Mcp,
            )
        })
    }

    #[tool(
        description = "Move an item to open, in_progress, blocked (with reason), done (a task, bug or debt only from in_progress, with a summary of what was done and what it leaves to remember: the ids of the notes recorded from it in notes, or why there is nothing in no_notes) or discarded (why, in reason). review: done, waiting for another conversation to approve it (required where the project turned review on), with what done takes. Returning work from review (in_progress or open): what is missing in reason; Jev picks from it the priority of what is left, unless priority gives it (the current one stays when no judge runs). awaiting_owner: waits on a choice or go-ahead only the owner gives, the question in reason and the alternatives in choices; show them to the owner (in Claude Code, AskUserQuestion) and record the answer here with choice or answer. in_progress on an item no one holds also claims it for this session, with what claim brings. Refused on an item another session holds: its status is that session's.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_status(&self, Parameters(p): Parameters<SetStatus>) -> ToolResult {
        let status = parse::<Status>(&p.status)?;
        let (reason, summary) = (given(p.reason), given(p.summary));
        let no_notes = given(p.no_notes);
        let (choice, answer) = (given(p.choice), given(p.answer));
        // Each option goes with one status, and a refusal names the one
        // out of place (#315): the reason with blocked, awaiting_owner,
        // discarded (#711) or a return from review; the summary, notes and no_notes with done
        // or review; the choices with awaiting_owner; the owner's answer
        // when leaving it.
        if reason.is_some()
            && !matches!(
                status,
                Status::Blocked
                    | Status::AwaitingOwner
                    | Status::Discarded
                    | Status::InProgress
                    | Status::Open
            )
        {
            return Err(format!(
                "reason is only accepted with status blocked, awaiting_owner or discarded (or \
                 in_progress or open, returning work from review), not {status}"
            ));
        }
        if !p.choices.is_empty() && status != Status::AwaitingOwner {
            return Err(format!(
                "choices are only accepted with status awaiting_owner, not {status}"
            ));
        }
        if p.priority.is_some() && !matches!(status, Status::InProgress | Status::Open) {
            return Err(format!(
                "priority is only accepted returning work from review (in_progress or open, with \
                 what is missing in reason), not {status}; to change it otherwise, update_item"
            ));
        }
        if p.priority.is_some() && (choice.is_some() || answer.is_some()) {
            return Err(
                "priority goes with returning work from review, choice and answer with the \
                 owner's answer to an item awaiting_owner: not together"
                    .into(),
            );
        }
        if (choice.is_some() || answer.is_some())
            && !matches!(status, Status::InProgress | Status::Open)
        {
            return Err(format!(
                "choice and answer record the owner's answer to an item awaiting_owner, with \
                 status in_progress (this conversation takes the work) or open, not {status}"
            ));
        }
        let closing = matches!(status, Status::Done | Status::Review);
        if !closing && (summary.is_some() || !p.notes.is_empty() || no_notes.is_some()) {
            return Err(
                "summary, notes and no_notes are only accepted with status done or review".into(),
            );
        }
        // Work returned from review with no priority given: Jev picks that
        // of what is left (#691), the return checked under the lock first
        // (nothing goes to the judge for one the write would refuse), the
        // judge outside it. The write is of the submission checked.
        let judged = match (p.priority, &choice, &answer) {
            (None, None, None) if matches!(status, Status::InProgress | Status::Open) => self
                .with(false, |s| s.return_check(p.id, status, reason.as_deref()))?
                .map(|check| {
                    let how = crate::priority_judge::decide_from_env(
                        check.item.clone(),
                        reason.as_deref().unwrap_or_default(),
                    );
                    (check, how)
                }),
            _ => None,
        };
        let (done, ask) = self.with(true, |s| {
            let before = s.get_item(p.id)?;
            let mut note = String::new();
            let mut done = format!("#{} -> {status}", p.id);
            match status {
                Status::Done | Status::Review => {
                    let kept = kept(p.notes.clone(), no_notes.clone())?;
                    if status == Status::Done {
                        // Done says what was done (#215): required on work.
                        s.finish_item(p.id, summary.as_deref(), kept.as_ref())?;
                        if before.status == Status::Review {
                            done = format!("#{} -> done: approved", p.id);
                        }
                    } else {
                        s.submit_review(p.id, summary.as_deref(), kept.as_ref())?;
                        done = format!(
                            "#{} -> review: another conversation approves it (start with \
                             review; a reviewer subagent counts), or the owner",
                            p.id
                        );
                    }
                    note = crate::similar::citation_note(
                        p.id,
                        &s.unlinked_citations(
                            p.id,
                            summary.as_deref().unwrap_or(""),
                            &before_text(&before),
                        )?,
                        &[],
                        Via::Mcp,
                    );
                }
                Status::AwaitingOwner => {
                    s.ask_owner(p.id, reason.as_deref().unwrap_or(""), &p.choices)?;
                    done = format!("#{} -> awaiting_owner\n{}", p.id, OWNER_NEXT);
                }
                // Only out of review (#659): the store refuses it for an
                // item that is not there, under its write lock. The
                // priority given, or else Jev's pick (#691), of the
                // submission checked.
                _ if p.priority.is_some() || judged.is_some() => {
                    let r = match (p.priority, &judged) {
                        (Some(given), _) => s.return_review(
                            p.id,
                            status,
                            reason.as_deref(),
                            ReturnPriority::Given(given),
                        )?,
                        (None, Some((check, how))) => {
                            s.return_checked(check, status, reason.as_deref(), how.clone())?
                        }
                        (None, None) => unreachable!("guarded: a priority given or Jev's pick"),
                    };
                    done = returned_line(s, p.id, status)?;
                    done.push_str(&priority_line(&r, p.id, Via::Mcp));
                }
                _ if before.status == Status::AwaitingOwner
                    && (choice.is_some() || answer.is_some()) =>
                {
                    let given = owner_answer(choice.as_deref(), answer.clone())?;
                    let r = s.answer_owner(p.id, &given, "chat", status == Status::InProgress)?;
                    done = answered_line(p.id, &given, &r);
                }
                // The owner's go-ahead on what they told to wait (#664): a
                // pick, with nothing left to pick, the store refuses.
                _ if before.waits_for_owner_release() && (choice.is_some() || answer.is_some()) => {
                    let given = match choice {
                        None => nomd_core::OwnerAnswer::Release(answer.clone()),
                        Some(_) => owner_answer(choice.as_deref(), answer.clone())?,
                    };
                    let r = s.answer_owner(p.id, &given, "chat", status == Status::InProgress)?;
                    done = answered_line(p.id, &given, &r);
                }
                _ if choice.is_some() || answer.is_some() => {
                    return Err(nomd_core::Error::Invalid(format!(
                        "#{} is {}: choice and answer record the owner's answer to an item \
                         awaiting_owner; answer alone, their go-ahead on an item they told to \
                         wait",
                        p.id, before.status
                    )));
                }
                // Checked as no return (#691): submitted for review since,
                // it is refused, not returned without Jev.
                _ => {
                    s.set_status_not_returning(p.id, status, reason.as_deref())?;
                    if before.status == Status::Review {
                        done = returned_line(s, p.id, status)?;
                    }
                }
            }
            let done = format!("{done}\n{note}").trim_end().to_owned();
            // Starting work on a free item claims it (the store does, #225),
            // with what a claim brings (#175): work need not go through
            // claim.
            if status != Status::InProgress
                || before.claimed_by.is_some()
                || !before.kind.is_work()
                || before.status == Status::Review
                || s.get_item(p.id)?.status != Status::InProgress
            {
                return Ok((done, None));
            }
            let claimed = if done.contains(", claimed by ") {
                done
            } else {
                format!("{done}, claimed by {}", Self::holder(s))
            };
            Ok((claimed, Some(s.related_ask(p.id))))
        })?;
        let Some(ask) = ask else {
            return Ok(done);
        };
        Ok(self.after_claim(done, ask, |s, done, read| {
            let related = Self::related(s, read, "MCP set_status").text();
            let hint = Self::hint(
                s,
                Piece::HintDone,
                "MCP set_status",
                nomd_core::context::HINT_DONE,
            );
            Ok(Self::with_hint(
                format!("{done}\n{related}").trim_end().to_owned(),
                hint,
            ))
        }))
    }

    #[tool(
        description = "Link two items (src blocks/related/supersedes/duplicates dst), or remove a link.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn link(&self, Parameters(p): Parameters<Link>) -> ToolResult {
        let kind = parse::<LinkKind>(&p.kind)?;
        if p.remove {
            self.with(true, |s| s.unlink(p.src, kind, p.dst))?;
            Ok(format!("removed #{} {kind} #{}", p.src, p.dst))
        } else {
            self.with(true, |s| s.link(p.src, kind, p.dst))?;
            Ok(format!("#{} {kind} #{}", p.src, p.dst))
        }
    }

    #[tool(
        description = "Start work: the item given, or the first of the to-do list (the next one). Claims it for this session and moves it to in_progress in one step, then shows it as show does (whole, or only what changed if this conversation already got it), with the decisions and notes related to it. Fails if another session holds it (without id, the first that no one holds is taken). Without id, the list is todo's with the same options: tags, only some topics' items, whatever the worktree's focus (a worktree with a focus takes only from its topics unless all_topics; with tags, all_topics changes nothing, nor all_tags without tags). With review: takes work in review to review it instead (the item given, or the first that this conversation did not submit; tags: only some topics' work).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn start(&self, Parameters(p): Parameters<Start>) -> ToolResult {
        // The filters pick the item from a list (#635): the id names it.
        if p.id.is_some() && (!p.tags.is_empty() || p.all_topics) {
            return Err(
                "tags and all_topics pick the item start takes from the to-do list (or from the \
                 work in review): leave them out with id, which names the item"
                    .into(),
            );
        }
        if p.review && p.all_topics {
            return Err(
                "all_topics lifts the worktree's focus, which review does not follow: work in \
                 review is taken whatever its topics (tags keeps some of them)"
                    .into(),
            );
        }
        if p.review {
            return self.start_review(p.id, &p.tags, p.all_tags);
        }
        let (id, head, text, mark, ask) = self.with(true, |s| {
            let holder = Self::holder(s);
            let id = match p.id {
                Some(id) => s.start_item(Some(id), &holder)?,
                None => s.start_next(&holder, &p.tags, p.all_tags, p.all_topics)?,
            };
            let mark = s.event_mark()?;
            // As show answers (#131): an item this conversation already got
            // comes as what changed since (the start's own claim included),
            // not whole a second time (#493).
            let text = s.show_text(id, render::History::from_flags(false, false), false)?;
            // Work returned from review: its priority, Jev's pick or to
            // reassess (#659, #691).
            let returned = returned_start_line(s, id, Via::Mcp)?;
            let head = format!("#{id} -> in_progress, claimed by {holder}\n{returned}\n{text}");
            Ok((id, head, text, mark, s.related_ask(id)))
        })?;
        Ok(self.after_claim(head, ask, |s, head, read| {
            Self::started(s, head, (id, &text, mark), read, Piece::HintDone)
        }))
    }

    /// The end of `start`: what is related to item `id`, which `head` shows
    /// with `text` read at `mark`, recorded as given only now: a start
    /// cancelled while the judge read leaves it not given (#314).
    fn started(
        s: &mut Store,
        head: &str,
        (id, text, mark): (i64, &str, i64),
        read: nomd_core::Result<RelatedRead>,
        hint: Piece,
    ) -> nomd_core::Result<String> {
        let related = Self::related(s, read, "MCP start").text();
        s.record_pull_seen(id, "MCP start", text, mark)?;
        let line = match hint {
            Piece::HintReview => nomd_core::context::HINT_REVIEW,
            _ => nomd_core::context::HINT_DONE,
        };
        let hint = Self::hint(s, hint, "MCP start", line);
        Ok(Self::with_hint(
            format!("{head}\n{related}").trim_end().to_owned(),
            hint,
        ))
    }

    /// `start` with review (#553): takes work in review for this
    /// conversation to review, shown as `start` shows work; without an id,
    /// of the topics `tags` if any (#635).
    fn start_review(&self, id: Option<i64>, tags: &[String], all_tags: bool) -> ToolResult {
        let (id, head, text, mark, ask) = self.with(true, |s| {
            let holder = Self::holder(s);
            let id = match id {
                Some(id) => s.start_review(Some(id), &holder)?,
                None => s.start_next_review(&holder, tags, all_tags)?,
            };
            let mark = s.event_mark()?;
            let text = s.show_text(id, render::History::from_flags(false, false), false)?;
            let by = s
                .review_submitter(id)?
                .unwrap_or_else(|| "the owner".to_owned());
            let head = format!(
                "#{id} in review (submitted by {by}), taken by {holder} to review it\n\n{text}"
            );
            Ok((id, head, text, mark, s.related_ask(id)))
        })?;
        Ok(self.after_claim(head, ask, |s, head, read| {
            Self::started(s, head, (id, &text, mark), read, Piece::HintReview)
        }))
    }

    #[tool(
        description = "Claim a task, bug or debt for this session before working on it (fails if another session holds it; decisions and notes are not claimed), or release it. A claim is held on started work only: claiming an open item moves it to in_progress, like start. A claim also lists, by title, the decisions and notes related to the item that this work needs (call show for one), or says there is none new.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn claim(&self, Parameters(p): Parameters<Claim>) -> ToolResult {
        let (head, ask) = self.with(true, |s| {
            let holder = Self::holder(s);
            if p.release {
                s.release(p.id, Some(&holder))?;
                return Ok((format!("#{} released", p.id), None));
            }
            s.claim(p.id, &holder)?;
            let head = format!("#{} claimed by {holder}", p.id);
            Ok((head, Some(s.related_ask(p.id))))
        })?;
        let Some(ask) = ask else {
            return Ok(head);
        };
        Ok(self.after_claim(head, ask, |s, head, read| {
            let mut related = Self::related(s, read, "MCP claim");
            if related.list.is_empty() && related.looked {
                // Said and recorded (#175): a claim that brought nothing is
                // told apart from one never made. Not when the lookup
                // failed (#418): there may be some.
                related.list =
                    "no related decision or note that this conversation does not have already"
                        .to_owned();
                // The claim stands without the record.
                if let Err(e) = s.record_text(
                    "pulled",
                    Piece::Claim,
                    Some("MCP claim"),
                    &format!("#{}: {}", p.id, related.list),
                    &nomd_core::context::DEFAULT_COUNTER,
                ) {
                    eprintln!("nomd: recording what the claim of #{} said: {e}", p.id);
                }
            }
            let hint = Self::hint(
                s,
                Piece::HintDone,
                "MCP claim",
                nomd_core::context::HINT_DONE,
            );
            Ok(Self::with_hint(
                format!("{head}\n{}", related.text()).trim_end().to_owned(),
                hint,
            ))
        }))
    }

    #[tool(
        description = "Start here: the project brief and objective, the handoffs not taken over yet, the work in progress, awaiting review, waiting on the owner and waiting on something outside, then the to-do list: the items that can be started now (open, no open blocker, no open child), most urgent first. The brief, objective and handoffs this conversation already got (the start of the session brings them) come only as a line saying so. limit: only the next N of them; tags: only some topics' items (a worktree with a focus lists only its topics unless all_topics).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn todo(&self, Parameters(p): Parameters<Todo>) -> ToolResult {
        // The instructions only point to the guide: the start brings it.
        let pointer = self.instructions == nomd_core::context::GUIDE_POINTER;
        let mut text = self.with(false, |s| {
            let mut out = String::new();
            let counter = &nomd_core::context::DEFAULT_COUNTER;
            // A start that never reached this conversation (the SessionStart
            // hook failed or timed out, or the message hook waited for it no
            // more and it built nothing, #700) did not give the guide the
            // instructions point to (#257): it comes here, once. A
            // subagent's conversation gets the subagent's.
            if pointer && !s.guide_given()? {
                let guide = if s.actor().agent.is_some() {
                    crate::hook::subagent_guide(s)?
                } else {
                    nomd_core::context::GUIDE.to_owned()
                };
                s.record_text("pulled", Piece::Guide, Some("MCP todo"), &guide, counter)?;
                out.push_str(&guide);
                out.push_str("\n\n");
                // The start's line on the markdown files still to convert
                // (#133), as they are now (#700): without it a conversation
                // asked to convert them does not know where they are.
                if s.actor().agent.is_none()
                    && !s.text_given(Piece::Md)?
                    && let Some(md) = s.md_pending_line()?
                {
                    s.record_text("pulled", Piece::Md, Some("MCP todo"), &md, counter)?;
                    out.push_str(&md);
                    out.push_str("\n\n");
                }
            }
            // What the start context already put in this conversation is
            // not sent again: one line stands for it. What it left out, or
            // a start that never came, is sent (#244), and recorded: the
            // next call does not send it again (#257).
            // The brief with the objective below it (#668): one piece.
            if let Some(project) = s.project_text()? {
                if s.brief_given()? {
                    let what = match (s.brief()?.is_some(), s.objective()?.is_some()) {
                        (true, true) => "the brief and the objective",
                        (true, false) => "the brief",
                        _ => "the objective",
                    };
                    out.push_str(&format!(
                        "project: {what}, already in this conversation\n\n"
                    ));
                } else {
                    s.record_text(
                        "pulled",
                        Piece::Project,
                        Some("MCP todo"),
                        &project,
                        counter,
                    )?;
                    out.push_str("project:\n");
                    out.push_str(&project);
                    out.push_str("\n\n");
                }
            }
            // The last event before the handoffs are read: one rewritten
            // after it is not in this text, even in the same second (#252).
            let mark = s.event_mark()?;
            let pending = s.pending_handoffs()?;
            let mut read = Vec::new();
            if !pending.is_empty() {
                out.push_str("pending handoffs:\n");
                for h in pending {
                    if s.handoff_given(h.id)? {
                        out.push_str(&format!("session {}: already in this conversation\n", h.id));
                    } else {
                        out.push_str(&render::handoff_aged(&h, Some(&s.age(&h.started_at)?)));
                        read.push(h);
                    }
                }
                out.push('\n');
            }
            // Read now: recording this session's handoff takes them over.
            s.record_handoffs_read(&read, "MCP todo", mark)?;
            let open = s.open_sessions()?;
            if !open.is_empty() {
                out.push_str("other open sessions:\n");
                for o in &open {
                    out.push_str(&render::open_session(o, &s.draft(o.id)?));
                    out.push('\n');
                }
                out.push('\n');
            }
            // What is started or waits comes first, in the order the start
            // shows it (#591).
            out.push_str(&render::work_sections(
                &s.work_sections(&p.tags, p.all_tags)?,
            ));
            out.push_str("todo:\n");
            out.push_str(&render::todo_view(
                &s.todo_view(&p.tags, p.all_tags, p.all_topics)?,
                p.limit,
            ));
            out.push_str(&render::waiting_line(&s.waiting_on_items()?));
            Ok(out)
        })?;
        // What the maintenance of a session this server opened left (#539),
        // once: with hooks, the start says it.
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let attention = std::mem::take(&mut state.attention);
        if !attention.is_empty() {
            text.push('\n');
            text.push_str(&attention);
        }
        Ok(text)
    }

    #[tool(
        description = "List items by status, kind or topics (default: everything not closed), the first 100 unless limit says otherwise; a line says how many more there are. Prefer a filter to a longer list; to find an item by its subject, search.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn list_items(&self, Parameters(p): Parameters<ListItems>) -> ToolResult {
        let filter = ItemFilter {
            statuses: parse_all(&p.status)?,
            kinds: parse_all(&p.kind)?,
            tags: p.tags,
            all_tags: p.all_tags,
            include_archived: false,
        };
        self.with(false, |s| {
            Ok(render::filtered_list(&s.list_items(&filter)?, p.limit))
        })
    }

    #[tool(
        description = "Full-text search over items (closed ones included), most relevant first.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn search(&self, Parameters(p): Parameters<Search>) -> ToolResult {
        let limit = search_limit(p.limit)?;
        self.with(false, |s| {
            let hits = s.search_tagged(&p.query, &p.tags, p.all_tags, limit)?;
            if hits.is_empty() {
                return Ok("(no matches)\n".to_owned());
            }
            Ok(hits
                .iter()
                .map(|h| render::item_line(&h.item) + "\n")
                .collect())
        })
    }

    #[tool(
        description = "Read the project's markdown files that `nomd md scan` archived out of the worktree, to convert them into the database. Without id: the inventory in the order to convert, the tracked files that cite or read them, and how. With id: one part (part, from 1) of about 6 000 characters, cut between paragraphs, never inside a sentence; refused while a file of an earlier step is open or one is not classified; skim: true, free at any step, gives only its outline and opening, to classify it. A part another conversation already read says so; a file another session is converting is refused, unless take_over.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn md_read(&self, Parameters(p): Parameters<MdRead>) -> ToolResult {
        let root = self.root.clone();
        self.with(true, |s| match p.id {
            None => {
                let files = s.md_files(None)?;
                // Who names them (#701), in the worktree the call comes from.
                let refs = if files.is_empty() {
                    String::new()
                } else {
                    let root = s.actor().worktree.as_ref().map_or(root, PathBuf::from);
                    nomd_core::mdrefs::text(nomd_core::mdrefs::of_inventory(&root, &files).as_ref())
                };
                Ok(format!(
                    "{}{refs}\n{}\n",
                    nomd_core::mdarchive::inventory_text(&files),
                    nomd_core::mdarchive::CONVERT_GUIDE
                ))
            }
            Some(id) => {
                let dir = s.md_archive_dir()?;
                let part = p.part.unwrap_or(1);
                if p.skim {
                    s.md_skim(&dir, id)
                } else if p.take_over {
                    s.md_take_over(&dir, id, part)
                } else {
                    s.md_part(&dir, id, part)
                }
            }
        })
    }

    #[tool(
        description = "Record what the skim of an archived markdown file found, before converting it: its main subject (rules, decisions, todo or other), which sets the order of the conversion, and one line on what it does.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn md_classify(&self, Parameters(p): Parameters<MdClassify>) -> ToolResult {
        self.with(true, |s| {
            s.md_classify(p.id, &p.category, &p.summary)?;
            Ok(format!(
                "md #{}: {}",
                p.id,
                p.category.trim().to_lowercase()
            ))
        })
    }

    #[tool(
        description = "Close an archived markdown file once converted into the database, with a one-line note of what it became. Files stay archived; keep: true puts one back, only when the user asks for it. Refused while a part is unread, and to a subagent that read only some of the parts (the agent that started it closes the file, with a note for all of it), unless force.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn md_done(&self, Parameters(p): Parameters<MdDone>) -> ToolResult {
        let root = self.root.clone();
        self.with(true, |s| {
            if p.keep {
                // Asked from the worktree the call comes from (#454), as the
                // CLI from the one it runs in: the file goes back into the
                // one it was archived from (#421), into this one only when
                // that one is gone.
                let root = s.actor().worktree.as_ref().map_or(root, PathBuf::from);
                let dir = s.md_archive_dir()?;
                let path = s.md_restore(&root, &dir, p.id, p.note.as_deref())?;
                Ok(format!("md #{}: put back at {path}", p.id))
            } else {
                s.md_done(p.id, p.note.as_deref().unwrap_or(""), p.force)?;
                Ok(format!("md #{}: converted", p.id))
            }
        })
    }

    #[tool(
        description = "Show one item in full: body, children, links, files, tags and dates; the first show of an open task, bug or debt this session has not claimed also lists, as claim does, its related decisions and notes. If this conversation already got the item (since its last compaction or /clear), only what changed since comes, or a line saying nothing did; full: true brings it whole again. With history: true, also every change: when it was made (UTC), on which branch, by which session, and the value before and after; ask for it for when something changed, who changed it or what it was before.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn show(&self, Parameters(p): Parameters<Show>) -> ToolResult {
        let (text, mark, ask) = self.with(false, |s| {
            // Asked before the item is recorded as given.
            let brings = s.show_brings_related(p.id, &Self::holder(s))?;
            // Before the read: a change after it is not in the text.
            let mark = s.event_mark()?;
            let text = s.show_text(
                p.id,
                render::History::from_flags(p.history, p.full_history),
                p.full,
            )?;
            if !brings {
                return Ok((
                    Self::shown(s, p.id, text, mark, Related::none())?,
                    mark,
                    None,
                ));
            }
            // Work may start from a show, without a claim (#175): the
            // first show of an open work item brings what a claim would.
            Ok((text, mark, Some(s.related_ask(p.id))))
        })?;
        let Some(ask) = ask else {
            return Ok(text);
        };
        let read = Self::judged(ask);
        self.with(false, |s| {
            let related = Self::related(s, read, "MCP show");
            Self::shown(s, p.id, text, mark, related)
        })
    }

    /// The end of `show`: item `id`, whose `text` was read at `mark`,
    /// recorded as given only now: a show cancelled while the judge read
    /// leaves it not given (#314).
    fn shown(
        s: &mut Store,
        id: i64,
        mut text: String,
        mark: i64,
        related: Related,
    ) -> nomd_core::Result<String> {
        s.record_pull_seen(id, "MCP show", &text, mark)?;
        let related = related.text();
        if !related.is_empty() {
            text = format!("{}\n\n{}", text.trim_end(), related.trim_end()) + "\n";
        }
        // How to start on it (#221): an open work item this conversation
        // does not hold, once per conversation.
        let item = s.get_item(id)?;
        if matches!(item.kind, Kind::Task | Kind::Bug | Kind::Debt)
            && !item.status.is_closed()
            && item.claimed_by.as_deref() != Some(Self::holder(s).as_str())
        {
            let line = nomd_core::context::HINT_START.replace("{id}", &id.to_string());
            let hint = Self::hint(s, Piece::HintStart, "MCP show", &line);
            if !hint.is_empty() {
                text = format!("{}\n\n{hint}\n", text.trim_end());
            }
        }
        Ok(text)
    }

    #[tool(
        description = "Record this session's handoff: what was done and the next step. Call before ending. Include what is still open from the handoffs you received: recording takes them over.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn record_session(&self, Parameters(p): Parameters<RecordSession>) -> ToolResult {
        let id = self.with(true, |s| s.record_session(&p.summary, &p.next_step))?;
        Ok(format!("session {id} recorded"))
    }

    #[tool(
        description = "Close a pending handoff whose next step is done or dropped, when you will not record a handoff that carries it on.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn close_handoff(&self, Parameters(p): Parameters<CloseHandoff>) -> ToolResult {
        self.with(true, |s| s.close_handoff(p.id))?;
        Ok(format!("handoff of session {} closed", p.id))
    }

    #[tool(
        description = "Replace the project brief: what the project is, its stack and where things are, read at the start of every session.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_brief(&self, Parameters(p): Parameters<SetBrief>) -> ToolResult {
        let changed = self.with(true, |s| s.set_brief(&p.text))?;
        Ok(if changed {
            "brief updated"
        } else {
            "brief unchanged"
        }
        .to_owned())
    }

    #[tool(
        description = "Replace the project objective: where the project wants to go, its mission, read below the brief at the start of every session. A new decision that diverges from it goes to the owner as a question. The owner's to set: write it in their words.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_objective(&self, Parameters(p): Parameters<SetObjective>) -> ToolResult {
        let changed = self.with(true, |s| s.set_objective(&p.text))?;
        Ok(if changed {
            "objective updated"
        } else {
            "objective unchanged"
        }
        .to_owned())
    }

    #[tool(
        description = "List the project's rules (the instructions CLAUDE.md used to hold).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn list_rules(&self, Parameters(p): Parameters<ListRules>) -> ToolResult {
        self.with(false, |s| {
            Ok(render::rule_list(&s.list_rules(p.include_inactive)?))
        })
    }

    #[tool(
        description = "Create a rule: a standing instruction for future sessions. A judge names the decisions and rules it diverges from or contradicts, with what to do; you decide. when / when_command: the words of the owner's message or the shell commands that bring it at the right moment (see set_rule_triggers, also for the hook when_command installs).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn create_rule(&self, Parameters(p): Parameters<CreateRule>) -> ToolResult {
        let scope = p.scope.unwrap_or_else(|| "project".to_owned());
        let triggers = rule_triggers(&p.when, &p.when_command);
        // Asked what it contradicts before it is written (#515), its text
        // checked first: a secret is refused before it leaves the machine.
        let judge = crate::similar::from_env();
        let asked = self.with(false, |s| {
            s.check_new_rule(&scope, &p.text, p.always, &triggers)?;
            Ok(crate::similar::new_rule(s, &p.text, judge.is_some()))
        })?;
        let read = asked.read(judge.as_deref());
        let (text, root) = self.with(true, |s| {
            let id = s.create_rule_with(&scope, &p.text, p.always, &triggers)?;
            let notes = read.notes(id, (&p.text, None), Via::Mcp);
            let text = with_words_note(
                s,
                id,
                format!("created rule R{id}\n{notes}").trim_end().to_owned(),
            )?;
            Ok((text, self.root_for(s)))
        })?;
        Ok(self.with_hook_note(text, &root, &triggers))
    }

    #[tool(
        description = "Change a rule's text, scope or always; what is not given stays. What brings it: set_rule_triggers; to stop it: set_rule_active.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn update_rule(&self, Parameters(p): Parameters<UpdateRule>) -> ToolResult {
        let patch = nomd_core::RulePatch {
            text: p.text,
            scope: p.scope,
            always: p.always,
            ..Default::default()
        };
        if patch.is_empty() {
            return Err("nothing to change: give text, scope or always".into());
        }
        self.with(true, |s| {
            let text = if s.update_rule(p.id, patch)? {
                format!("updated R{}", p.id)
            } else {
                format!("R{}: nothing changed", p.id)
            };
            if p.always == Some(true) {
                with_words_note(s, p.id, text)
            } else {
                Ok(text)
            }
        })
    }

    #[tool(
        description = "Replace what brings a rule at the right moment: when, words or phrases of the owner's message (matched by their stems); when_command, patterns of the shell command the agent is about to run (`*` any characters: \"git tag*\"; each is matched with every command of a line on its own, so one with `&`, `|`, `;`, braces or parentheses is refused), brought before it runs by the hook on shell commands, which this adds to the project's harness settings where nomd's hooks are installed without it. Both empty: the rule comes by search only.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_rule_triggers(&self, Parameters(p): Parameters<SetRuleTriggers>) -> ToolResult {
        let triggers = rule_triggers(&p.when, &p.when_command);
        let text = if triggers.is_empty() {
            format!("R{}: no triggers, it comes by search only", p.id)
        } else {
            let list: Vec<String> = triggers.iter().map(ToString::to_string).collect();
            format!("R{} comes with: {}", p.id, list.join(", "))
        };
        let (text, root, firing) = self.with(true, |s| {
            s.set_rule_triggers(p.id, &triggers)?;
            let text = with_words_note(s, p.id, text)?;
            Ok((text, self.root_for(s), s.active_triggers(p.id)?))
        })?;
        Ok(self.with_hook_note(text, &root, &firing))
    }

    #[tool(
        description = "The project's topics: the only values item tags take. Each has a description of what belongs under it, aliases and item counts by status. Read it before tagging; filter items by topic with list_items.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn list_topics(&self) -> ToolResult {
        self.with(false, |s| {
            let (version, topics) = s.list_topics()?;
            Ok(render::topic_list(version, &topics))
        })
    }

    #[tool(
        description = "Register a new topic, only when no existing one fits (call list_topics first and pass its topics_version as seen_version). Refused when it is the same as or close to an existing topic, by name or by meaning (a language model compares it with the descriptions; takes a few seconds): synonyms as separate topics split the search.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn create_topic(&self, Parameters(p): Parameters<CreateTopic>) -> ToolResult {
        let new = NewTopic {
            name: p.name,
            description: p.description,
            aliases: p.aliases,
            distinct_from: p.distinct_from.into_iter().collect(),
            seen_version: p.seen_version,
        };
        // The judge outside the lock (#535); the write checks the topics
        // again.
        let ask = self.with(false, |s| s.topic_ask(&new))?;
        let reading = ask
            .judge(crate::judge::from_env().as_ref())
            .map_err(|e| e.to_string())?;
        let created = self.with(true, |s| s.create_topic_read(new, &reading))?;
        Ok(with_note(
            format!("created topic {}", created.value),
            created.note,
        ))
    }

    #[tool(
        description = "Change a topic's description or aliases.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn update_topic(&self, Parameters(p): Parameters<UpdateTopic>) -> ToolResult {
        let patch = TopicPatch {
            description: p.description,
            add_aliases: p.add_aliases,
            remove_aliases: p.remove_aliases,
            distinct_from: p.distinct_from.into_iter().collect(),
            seen_version: p.seen_version,
        };
        let name = p.name;
        let ask = self.with(false, |s| s.topic_update_ask(&name, &patch))?;
        let reading = ask
            .judge(crate::judge::from_env().as_ref())
            .map_err(|e| e.to_string())?;
        let updated = self.with(true, |s| s.update_topic_read(&name, patch, &reading))?;
        let text = if updated.value {
            format!("updated topic {name}")
        } else {
            format!("{name}: nothing changed")
        };
        Ok(with_note(text, updated.note))
    }

    #[tool(
        description = "Merge two topics that mean the same: the items of `from` move to `into`, and `from` becomes an alias of `into`.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    fn merge_topic(&self, Parameters(p): Parameters<MergeTopic>) -> ToolResult {
        let n = self.with(true, |s| s.merge_topic(&p.from, &p.into))?;
        Ok(format!(
            "merged {} into {} ({n} item(s) retagged)",
            p.from, p.into
        ))
    }

    #[tool(
        description = "Deactivate or reactivate a rule (rules are never deleted). Reactivating one with command triggers adds the hook they need, as set_rule_triggers does.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_rule_active(&self, Parameters(p): Parameters<SetRuleActive>) -> ToolResult {
        let (root, firing) = self.with(true, |s| {
            s.set_rule_active(p.id, p.active)?;
            Ok((self.root_for(s), s.active_triggers(p.id)?))
        })?;
        let state = if p.active { "activated" } else { "deactivated" };
        Ok(self.with_hook_note(format!("R{} {state}", p.id), &root, &firing))
    }
}

/// The answer of the tool call `answer` makes; when it panics, a tool
/// error with the panic's message (#255). Left to rmcp, the panic would end
/// the task serving the call, which then never answers.
async fn unpanicked(
    tool: &str,
    answer: impl Future<Output = Result<rmcp::model::CallToolResponse, rmcp::ErrorData>>,
) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
    use rmcp::handler::server::tool::IntoCallToolResult;
    match AssertUnwindSafe(answer).catch_unwind().await {
        Ok(answer) => answer,
        Err(panic) => {
            let message = panic
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("no message");
            Err::<String, String>(format!(
                "internal error: nomd panicked in {tool}: {message}. This is a bug in nomd; \
                 the server goes on. A write still under way was undone, one already finished \
                 stands: check before repeating the call"
            ))
            .into_call_tool_result()
        }
    }
}

/// A call's arguments as kept in the session's log (#499): JSON, with
/// each text's secrets masked and each long text cut (a body is in the
/// item's history already). Masked before the cut (#311): cut first, a key
/// across the cut loses its shape, and `log_call`, which masks the JSON,
/// kept its start. Masked as JSON, with the names at hand (#737): each text
/// on its own, that of a name of a secret was cut as any other, and what a
/// cut leaves (`…`) reads as a placeholder.
fn call_args(args: &rmcp::model::JsonObject) -> String {
    fn shorten(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::String(s) => {
                if s.chars().count() > ARG_CHARS {
                    *s = nomd_core::draft::cut(s, ARG_CHARS);
                }
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(shorten),
            serde_json::Value::Object(o) => o.values_mut().for_each(shorten),
            _ => {}
        }
    }
    let json = serde_json::Value::Object(args.clone()).to_string();
    let masked = nomd_core::secrets::mask_json(&json);
    // Only strings change, so it is still JSON; if it were not, nothing of
    // it would be kept.
    let mut v: serde_json::Value = serde_json::from_str(&masked).unwrap_or_default();
    shorten(&mut v);
    v.to_string()
}

/// How much of each text argument the session's log keeps.
const ARG_CHARS: usize = 160;

/// The text of an answer, and whether it is an error.
fn answer_text(answer: &Result<rmcp::model::CallToolResponse, rmcp::ErrorData>) -> (String, bool) {
    match answer {
        Ok(rmcp::model::CallToolResponse::Complete(r)) => (
            r.content
                .iter()
                .filter_map(|c| c.as_text().map(|t| t.text.as_str()))
                .collect(),
            r.is_error == Some(true),
        ),
        Ok(_) => (String::new(), false),
        Err(e) => (e.message.to_string(), true),
    }
}

impl Nomd {
    /// Serves one tool call, off the runtime's thread ([`Nomd::call_tool`]):
    /// the router's call, with the call's `tool_use_id` and cancellation at
    /// hand ([`CALL`]) so [`Nomd::with`] knows which conversation it is in
    /// and when to stop, then its record in the session's log.
    fn serve_call(
        &self,
        runtime: &tokio::runtime::Handle,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        use rmcp::handler::server::tool::IntoCallToolResult;
        // Where the server's harness puts them (Codex's `callId` and
        // `sessionId`, #649).
        let call = self.harness.call_from_meta(&context.meta);
        let call_id = call.clone();
        let session = crate::harness::session_from_meta(&context.meta, self.harness);
        let agent = crate::harness::agent_from_meta(&context.meta, self.harness);
        let named = session.clone().map(|s| (s, agent.clone()));
        let tool = request.name.clone();
        let args = request.arguments.as_ref().map(call_args);
        let misplaced = misplaced(&tool, request.arguments.as_ref());
        let started = Arc::new(Mutex::new(None));
        // rmcp cancels it when the client cancels the call, or when the
        // server stops with the call under way.
        let token = context.ct.clone();
        let cancelled: Interrupt = Arc::new(move || token.is_cancelled());
        let scope = CallScope {
            id: call,
            session,
            agent,
            started: Arc::clone(&started),
            cancelled: Arc::clone(&cancelled),
        };
        let tcc = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
        // The tools are blocking functions: their futures end at the first
        // poll, which happens here, on this thread.
        let answer = match misplaced {
            Some(why) => Err::<String, String>(why).into_call_tool_result(),
            None => runtime.block_on(unpanicked(
                &tool,
                CALL.scope(scope, Self::tool_router().call(tcc)),
            )),
        };
        let started = started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .or_else(|| self.refused_call(call_id.as_deref(), named));
        if let Some(started) = started {
            self.log_call(started, &tool, args.as_deref(), &answer, cancelled());
        }
        answer
    }

    /// The conversation of a call refused before [`Nomd::with`] (its
    /// arguments did not parse), as the PreToolUse hook recorded it, so the
    /// session's log has it too; without that record, the session the
    /// call's `_meta` names (`named`, with its subagent), if it is open
    /// (#651); `None` with neither.
    fn refused_call(
        &self,
        call: Option<&str>,
        named: Option<(String, Option<String>)>,
    ) -> Option<Started> {
        let mut guard = self.state.lock().unwrap_or_else(|poisoned| {
            self.state.clear_poison();
            poisoned.into_inner()
        });
        let store = &mut guard.store;
        store.check_version().ok()?;
        // The mark is read with nothing stranded, as every call reads
        // (review of 55f359a).
        store.settle().ok()?;
        let origin = match call {
            Some(call) => store.call_origin(call).ok()?,
            None => None,
        };
        let (session, agent) = match origin {
            Some(o) => (o.session, o.agent),
            None => {
                let before = store.actor().session_id;
                let (ext, agent) = named?;
                let open = store.join_open_session(&ext);
                store.set_session(before);
                (open.ok()??, agent)
            }
        };
        Some(Started {
            session,
            agent,
            mark: store.call_mark().ok()?,
        })
    }

    /// Records the call that started as `started` in the session's log
    /// (#499). A failure goes to stderr: the call was answered. One the
    /// client `cancelled` goes as failed (#314): rmcp does not send its
    /// answer, which the error keeps when the call went to its end.
    fn log_call(
        &self,
        started: Started,
        tool: &str,
        args: Option<&str>,
        answer: &Result<rmcp::model::CallToolResponse, rmcp::ErrorData>,
        cancelled: bool,
    ) {
        let (mut text, failed) = answer_text(answer);
        if cancelled && !failed {
            text =
                format!("cancelled by the client; it went to its end, its answer not sent: {text}");
        }
        let mut guard = self.state.lock().unwrap_or_else(|poisoned| {
            self.state.clear_poison();
            poisoned.into_inner()
        });
        let store = &mut guard.store;
        store.set_session(Some(started.session));
        store.set_agent(started.agent);
        // A call that stopped early (an error before its work, a panic)
        // may have left its own.
        store.set_interrupt(None);
        let mut call = NewCall::new(CallVia::Mcp, tool);
        call.args = args;
        if failed || cancelled {
            call.error = Some(&text);
        } else {
            call.answer = Some(&text);
        }
        if let Err(e) = store.log_call(&started.mark, &call) {
            eprintln!("nomd: recording {tool} in the session's log: {e}");
        }
    }

    /// Ends the sessions this server opened, once its client is gone
    /// (#317): with no hooks, no SessionEnd will, and their claims would
    /// keep the items they left in progress from every later conversation.
    /// Its own without `_meta`, and those an MCP server opened under the id
    /// a call's `_meta` named that it works in, one per conversation, when
    /// no other server still works in them (`owners`, #644): the last to
    /// stop ends them, also when the one that opened them died. As
    /// SessionEnd does: at the commit the server's worktree is on, its
    /// claims released, and its draft made its handoff if it left none. A
    /// session a hook opened is left to its hooks, and so is one a hook
    /// took over or ended meanwhile, up to the instant the session would
    /// end: who opened it is read by the update that ends it
    /// (`Store::close_session_opened_by`). A failure goes to stderr: the
    /// session stays open, for `verify --fix`.
    fn end_own_session(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|poisoned| {
            self.state.clear_poison();
            poisoned.into_inner()
        });
        let state = &mut *guard;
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
                .and_then(|()| store.close_session_opened_by(id, head.as_deref(), OpenedBy::Mcp));
            if let Err(e) = ended {
                eprintln!("nomd: ending session {id}, which this server opened: {e}");
            }
        }
    }
}

/// Every tool this server offers (name, description, input schema), sorted
/// by name: what `nomd web` documents.
pub(crate) fn tools() -> Vec<rmcp::model::Tool> {
    Nomd::tool_router().list_all()
}

// The instructions are the guide that also opens every session, or a
// pointer to it when the SessionStart hook brings it; the macro takes a
// literal only, so get_info is written here.
#[tool_handler]
impl ServerHandler for Nomd {
    /// The call, on a thread of its own (#314): a tool blocks, on a judge
    /// for seconds, and on the runtime's thread the server would read
    /// nothing meanwhile, not even the cancellation of this call.
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        use rmcp::handler::server::tool::IntoCallToolResult;
        let nomd = self.clone();
        let tool = request.name.clone();
        let runtime = tokio::runtime::Handle::current();
        let work = tokio::task::spawn_blocking(move || nomd.serve_call(&runtime, request, context));
        match work.await {
            Ok(answer) => answer,
            Err(e) => Err::<String, String>(format!(
                "internal error: nomd's work on {tool} ended without an answer ({e}). This is a \
                 bug in nomd; the server goes on. Check what it wrote before repeating the call"
            ))
            .into_call_tool_result(),
        }
    }

    async fn list_skills(
        &self,
        _: Option<rmcp::model::PaginatedRequestParams>,
        _: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListSkillsResult, rmcp::ErrorData> {
        Ok(rmcp::model::ListSkillsResult::with_all_items(vec![
            crate::skill::entry(),
        ]))
    }

    async fn get_skill(
        &self,
        request: rmcp::model::GetSkillRequestParams,
        _: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::GetSkillResult, rmcp::ErrorData> {
        if request.uri != crate::skill::URI {
            return Err(rmcp::ErrorData::invalid_params(
                format!("no skill at {}", request.uri),
                None,
            ));
        }
        Ok(rmcp::model::GetSkillResult::new(crate::skill::entry()))
    }

    /// The skill's file, the one resource there is.
    async fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        _: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, rmcp::ErrorData> {
        use rmcp::model::{ReadResourceResult, ResourceContents};
        if request.uri != crate::skill::URI {
            return Err(rmcp::ErrorData::resource_not_found(
                format!("no resource at {}", request.uri),
                None,
            ));
        }
        let file = ResourceContents::text(crate::skill::text(), request.uri)
            .with_mime_type("text/markdown");
        Ok(ReadResourceResult::new(vec![file]).into())
    }

    fn get_info(&self) -> rmcp::model::ServerConfig {
        rmcp::model::ServerConfig::new(
            rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                // The Skills extension rides on resources.
                .enable_resources()
                .enable_skills()
                .build(),
        )
        .with_server_info(rmcp::model::Implementation::new(
            "nomd",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(self.instructions.to_string())
    }
}

/// Serves MCP on stdin/stdout until the client disconnects (closes stdin),
/// then ends the session the server started itself, if it did (#317).
/// Nothing else may write to stdout while it runs.
pub fn serve(
    store: Store,
    db: PathBuf,
    cwd: PathBuf,
    root: PathBuf,
    harness: Harness,
) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let nomd = Nomd::new(store, db, cwd, root, harness);
    let served = runtime.block_on({
        let nomd = nomd.clone();
        async move {
            let service = match nomd.serve(rmcp::transport::stdio()).await {
                // The client went before it settled on a protocol, as the MCP
                // SDK's probe does: it asks `server/discover` of a process of
                // its own and closes it, on every start of DeepSeek Harness
                // (#793). Not a failure to exit with and print there.
                Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
                service => service?,
            };
            service.waiting().await?;
            anyhow::Ok(())
        }
    });
    // Dropping the runtime waits for the calls still under way, which the
    // service's end cancelled: they stop before their next write and go
    // into the session's log before it ends.
    drop(runtime);
    nomd.end_own_session();
    served
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::Actor;
    use std::cell::RefCell;
    use std::collections::HashMap;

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

    /// Session `id` of `db`: whether it is open, what opened it and what
    /// ended it.
    fn seen(db: &Path, id: i64) -> (bool, Option<OpenedBy>, Option<OpenedBy>) {
        let s = Store::open(db, Actor::default()).unwrap();
        let seen = s.see_session(SessionKey::Id(id)).unwrap().unwrap();
        (seen.open, seen.opened_by, seen.ended_by)
    }

    const MCP: Option<OpenedBy> = Some(OpenedBy::Mcp);

    /// Who holds each of the items `ids` of `db`.
    fn holders(db: &Path, ids: &[i64]) -> Vec<Option<String>> {
        let s = Store::open(db, Actor::default()).unwrap();
        ids.iter()
            .map(|id| s.get_item(*id).unwrap().claimed_by)
            .collect()
    }

    /// A tool whose work panics inside the store, as `md_read` did on a cut
    /// in the middle of a multibyte space (#272).
    fn panicking_tool(nomd: &Nomd) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        use rmcp::handler::server::tool::IntoCallToolResult;
        nomd.with(false, |_| -> nomd_core::Result<String> {
            panic!("start byte index 3 is not a char boundary")
        })
        .into_call_tool_result()
    }

    #[tokio::test]
    async fn a_panicking_tool_answers_with_an_error_and_the_next_call_works() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory(Actor::default()).unwrap();
        let nomd = Nomd::new(
            store,
            dir.path().join("state.db"),
            dir.path().to_owned(),
            dir.path().to_owned(),
            Harness::ClaudeCode,
        );

        let answer = unpanicked("md_read", async { panicking_tool(&nomd) }).await;
        let Ok(rmcp::model::CallToolResponse::Complete(result)) = answer else {
            panic!("the panic did not become a tool result: {answer:?}");
        };
        assert_eq!(result.is_error, Some(true));
        let text = serde_json::to_value(&result).unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            text.contains("panicked in md_read: start byte index 3 is not a char boundary"),
            "{text}"
        );
        assert!(nomd.state.is_poisoned());

        nomd.with(false, |s| s.list_topics()).unwrap();
        assert!(!nomd.state.is_poisoned());
        let id = nomd
            .with(true, |s| {
                s.create_item(NewItem::new(Kind::Task, "Still writes after a panic"))
            })
            .unwrap();
        assert!(nomd.with(false, |s| s.get_item(id)).is_ok());
    }

    #[tokio::test]
    async fn an_answer_without_a_panic_passes_through() {
        let answer = unpanicked("todo", async {
            use rmcp::handler::server::tool::IntoCallToolResult;
            Ok::<String, String>("all done".into()).into_call_tool_result()
        })
        .await;
        let Ok(rmcp::model::CallToolResponse::Complete(result)) = answer else {
            panic!("{answer:?}");
        };
        assert_ne!(result.is_error, Some(true));
    }

    /// #311: each text of a call's arguments is masked whole before it is
    /// cut: a key across the cut no longer leaves its start in the log.
    #[test]
    fn a_calls_arguments_are_masked_before_the_cut() {
        const GH: &str = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
        // The key goes past the cut; masked, the text fits.
        let start = "y".repeat(ARG_CHARS - 30);
        let args = serde_json::json!({
            "body": format!("{start} {GH} end"),
            "files": [format!("token={GH}")],
            "title": "z".repeat(ARG_CHARS + 1),
            "id": 7,
        });
        let kept: serde_json::Value =
            serde_json::from_str(&call_args(args.as_object().unwrap())).unwrap();
        assert_eq!(
            kept["body"],
            format!("{start} [secret: a GitHub token] end")
        );
        assert_eq!(kept["files"][0], "token=[secret: a GitHub token]");
        assert_eq!(kept["title"], format!("{}…", "z".repeat(ARG_CHARS)));
        assert_eq!(kept["id"], 7);
        // #737: the text of a name of a secret, longer than the cut, is
        // masked whole, at any depth.
        let long = "correct horse battery ".repeat(10);
        let args = serde_json::json!({ "password": long, "auth": { "api_key": long } });
        let kept: serde_json::Value =
            serde_json::from_str(&call_args(args.as_object().unwrap())).unwrap();
        let a = "[secret: a password or token assigned to a name]";
        assert_eq!(kept["password"], a);
        assert_eq!(kept["auth"]["api_key"], a);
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
            let mut a = Store::open(&db, Actor::default()).unwrap();
            let first = a.create_item(NewItem::new(Kind::Task, "A's")).unwrap();
            let second = a.create_item(NewItem::new(Kind::Task, "B's")).unwrap();
            let id = a
                .open_session(Some("ses_a"), Harness::OpenCode.mcp_opener())
                .unwrap();
            let holder = nomd_core::session_holder(id);
            a.claim(first, &holder).unwrap();
            let path = db.clone();
            on("seen", move || {
                let owners = Owners::of(&path).unwrap();
                let held = owners.lock().unwrap();
                assert!(!owners.give_up(&held, id, None).unwrap());
                assert!(a.close_session_opened_by(id, None, OpenedBy::Mcp).unwrap());
            });
            let way = match by {
                "env" => Way::Env("ses_a"),
                "meta" => Way::Meta("ses_a"),
                _ => Way::Found(id),
            };
            let b = server(&db);
            {
                let mut state = b.state.lock().unwrap();
                let entered = state.enter(way, Harness::OpenCode);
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
            b.end_own_session();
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
                let mut a = Store::open(&db, Actor::default()).unwrap();
                let first = a.create_item(NewItem::new(Kind::Task, "A's")).unwrap();
                let second = a.create_item(NewItem::new(Kind::Task, "B's")).unwrap();
                let id = a
                    .open_session(Some("ses_a"), Harness::OpenCode.mcp_opener())
                    .unwrap();
                let holder = nomd_core::session_holder(id);
                a.claim(first, &holder).unwrap();
                on("seen", move || {
                    if end == "hook" {
                        // As the SessionEnd hook does (`hook.rs`).
                        assert_eq!(a.attach_session("ses_a").unwrap(), Some(id));
                        a.set_turn_open(false).unwrap();
                        a.end_session_by_hook(None).unwrap();
                    } else {
                        // As `verify --fix` does a quiet one.
                        a.close_session(id, None).unwrap();
                    }
                });
                let way = match by {
                    "env" => Way::Env("ses_a"),
                    "meta" => Way::Meta("ses_a"),
                    _ => Way::Found(id),
                };
                let ended_by = (end == "hook").then_some(OpenedBy::Hook);
                let case = format!("ended by {end}, by {by}");
                let b = server(&db);
                let mut state = b.state.lock().unwrap();
                let entered = state.enter(way, Harness::OpenCode);
                assert!(MEANWHILE.with(|m| m.borrow().is_empty()), "{case}");
                assert_eq!(holders(&db, &[first]), [None], "{case}");
                let claimed = state.store.claim(second, &holder);
                if by == "meta" {
                    assert_eq!(entered, Ok(Some(id)), "{case}");
                    assert!(matches!(state.own.get(&id), Some(Own::Shared(_))), "{case}");
                    assert_eq!(seen(&db, id), (true, MCP, None), "{case}");
                    claimed.unwrap();
                    drop(state);
                    b.end_own_session();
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

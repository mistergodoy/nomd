//! A tool call served: in its conversation, on a thread of its own, and recorded
//! in the session's log.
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

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use nomd_core::context::Piece;
use nomd_core::session_log::{CallVia, NewCall};
use nomd_core::{Interrupt, Store};

use super::items::misplaced;
use super::session::{Own, Way};
use super::{Nomd, State};
use crate::changes::OnStore;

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

impl Nomd {
    /// Runs `f` on the store, in the conversation that makes the call and
    /// on the branch of the worktree it makes it from (#454). Writes read
    /// the branch again: it may have changed since the last call. Nothing
    /// once the client cancelled the call, and no write from the moment it
    /// does (#314).
    pub(super) fn with<T>(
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
            if !store.text_ever_given(Piece::Instructions).map_err(err)? {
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
}

/// A change made through the server takes the store for each of its steps, and
/// leaves it while a judge reads.
impl OnStore for &Nomd {
    type Error = String;

    fn on<T>(
        &mut self,
        write: bool,
        step: impl FnOnce(&mut Store) -> nomd_core::Result<T>,
    ) -> Result<T, String> {
        self.with(write, step)
    }

    fn refused(why: String) -> String {
        why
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
                    *s = nomd_core::text::cut(s, ARG_CHARS);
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
    /// Serves one tool call, off the runtime's thread ([`rmcp::ServerHandler::call_tool`]):
    /// the router's call, with the call's `tool_use_id` and cancellation at
    /// hand ([`CALL`]) so [`Nomd::with`] knows which conversation it is in
    /// and when to stop, then its record in the session's log.
    pub(super) fn serve_call(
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::{Actor, Kind, NewItem};

    use crate::harness::Harness;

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
}

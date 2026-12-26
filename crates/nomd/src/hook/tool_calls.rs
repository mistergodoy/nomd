//! PreToolUse: the rules a shell command brings (#202), and whose conversation
//! makes a call of nomd's MCP tools (#254).

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;
use nomd_core::context::{COMMAND_BUDGET, DEFAULT_COUNTER};

use super::Event;
use super::input::Input;
use super::outcome::context_output;
use super::place::{Opened, open_without_git};
use crate::harness::Harness;

/// PreToolUse on shell commands (#202, [`Harness::shell_tools`]): the rules
/// whose command trigger matches the command the agent is about to run, once
/// per conversation. It runs before every shell command, so it stays cheap: no
/// git where the `.git` entries lead to the database ([`open_without_git`];
/// the actor has no branch: it writes only deliveries and the runs of nomd the
/// command makes), and no output for a command no rule names. A session the
/// hooks did not open, or a call without a command (a Monitor on a WebSocket),
/// gets nothing.
///
/// But for a subagent that is a session of its own (ZCode,
/// [`Harness::child_session`]): nomd has no session of it, and its hook
/// does not name its parent's (#795). It gets the rules with nothing
/// recorded, so before every command they match, not once.
///
/// It also records the conversation of each run of nomd the command has,
/// a subagent's or the main one's (#525, `nomd_core::shell_calls`): the
/// nomd it starts knows the session from its environment, not the
/// subagent, and takes it from there. That record failing costs the
/// command only its subagent (the nomd counts as the main conversation's),
/// not its rules: it is said on stderr and the hook goes on.
pub(super) fn command_rules(
    cwd: &Path,
    db: Option<PathBuf>,
    session: &str,
    input: &Input,
    harness: Harness,
    until: Instant,
) -> Result<Option<String>> {
    let Some(command) = input
        .tool_input
        .as_ref()
        .and_then(|t| t["command"].as_str())
        .filter(|c| !c.trim().is_empty())
    else {
        return Ok(None);
    };
    let mut store = open_without_git(cwd, db, session, until)?.store;
    if store.attach_session(session)?.is_none() && !harness.child_session(session) {
        return Ok(None);
    }
    store.set_agent(input.agent_id.clone());
    store.set_context_via(Event::PreToolUse.name());
    // The command is read as its tool's shell writes it (#458): the
    // Monitor's runs "in the same shell environment as Bash" (its
    // description in Claude Code); Codex's Bash, PowerShell on Windows
    // (#649).
    let named = input.tool_input.as_ref().and_then(|t| t["shell"].as_str());
    let shell = harness.command_shell(input.tool_name.as_deref().unwrap_or_default(), named);
    if let Err(e) = store.record_shell_call(command, shell) {
        eprintln!("nomd: recording the runs of nomd of the command for its conversation: {e}");
    }
    let ctx = store.context_command(command, shell, COMMAND_BUDGET, &DEFAULT_COUNTER)?;
    Ok(context_output(Event::PreToolUse, &ctx.text))
}

/// PreToolUse on nomd's MCP tools: records which conversation makes the
/// call (`tool_calls`, by its id `call`: Claude Code's `tool_use_id`, or
/// where the harness puts it, [`Harness::call_id_field`]): the session, and
/// the subagent when one makes it (#146). The MCP server reads it back
/// from the call's `_meta`: after a `/clear` its process goes on in
/// another session than the one it started in, and only the call says
/// which (#254). Also the folder git is read in for it ([`locate`](super::place::locate)): the
/// server stays in the folder it started in, and what the call writes
/// takes the branch of the worktree the conversation is in (#454). No
/// output: the call goes on as Claude Code would let it. A session the
/// hooks did not open records nothing.
pub(super) fn record_call(
    cwd: &Path,
    db: Option<PathBuf>,
    session: &str,
    call: Option<&str>,
    input: &Input,
    until: Instant,
) -> Result<Option<String>> {
    let Some(call) = call.filter(|c| !c.trim().is_empty()) else {
        return Ok(None);
    };
    let Opened { mut store, dir, .. } = open_without_git(cwd, db, session, until)?;
    if store.attach_session(session)?.is_some() {
        store.record_call(
            call,
            input.agent_id.as_deref(),
            input.agent_type.as_deref(),
            Some(&dir.to_string_lossy()),
        )?;
    }
    Ok(None)
}

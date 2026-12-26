//! The agent harnesses nomd serves (decision #647, #648): what varies from
//! one to another, in one place, instead of Claude Code's names spread over
//! the hooks, the CLI and the MCP server.
//!
//! The hooks of Claude Code are the canonical input: Codex, Kimi Code and
//! ZCode copied their format (JSON on stdin with `session_id`, `cwd` and
//! `hook_event_name`; `hookSpecificOutput.additionalContext` and
//! `decision: block` out; exit 2 blocks). So `nomd hook <event>` stays the
//! one entry point, and a harness is named on its command line:
//! `nomd hook --harness <h> <event>` ([`Harness::hook_args`]), never told
//! from the fields of its input, which change from version to version.
//! Without `--harness`, Claude Code, which is what `init --hooks` installs.
//! `--harness` goes before the event: a nomd from before it reads the
//! harness as the event, which it does not know, and fails without blocking
//! (`hook::refused`, #289), the message's hook included. One that names a
//! harness this nomd does not know fails the same way. After the event
//! (`hook <event> --harness <h>`), which clap would take, the hook is
//! refused without blocking (`hook::misplaced_harness`): a nomd from before
//! `--harness` would read it as that event's hook and block the message.
//!
//! What a harness changes ([`Harness`]):
//! - the tools that run a shell command, for the rules with a command
//!   trigger (#202, [`Harness::shell_tools`]): Bash, PowerShell and Monitor
//!   in Claude Code; Bash in Codex, Kimi Code (Git Bash on Windows) and
//!   ZCode; `shell` in OpenCode 2, whose plugin gives the command as
//!   `tool_input.command`; `bash` and `pwsh` in DeepSeek Harness;
//! - which shell writes that command ([`Harness::command_shell`]): Codex's
//!   `Bash` runs PowerShell on Windows, as Claude Code's `PowerShell` does,
//!   and OpenCode's `shell` the one its plugin names;
//! - where the PreToolUse input has the call's id
//!   ([`Harness::call_id_field`]): `tool_use_id`, or `tool_call_id` in Kimi
//!   Code; and where the MCP server gets it back, in the call's `_meta`
//!   ([`Harness::meta_call_id`]): `claudecode/toolUseId`, or Codex's `callId`.
//!   OpenCode sends no call id, but its session's: a subagent's, which
//!   SubagentStart records;
//! - which messages the harness writes itself ([`Harness::automatic`]):
//!   only Claude Code's are known. Codex runs UserPromptSubmit on what the
//!   user (or, in a subagent's thread, the agent that started it) writes,
//!   never on a message between agents (`inspect_pending_input`, Codex
//!   rust-v0.178.0), so it has none to tell apart;
//! - whether its transcript is in Claude Code's format, which the
//!   summarizer reads ([`Harness::claude_transcript`]): elsewhere the
//!   session's draft stays its handoff;
//! - the events its hooks cover ([`Harness::events`]): PreCompact only
//!   where its output instructs the compaction's summary (Claude Code), and
//!   SubagentStart, SubagentStop and SessionEnd only where the harness has
//!   them;
//! - how much of a hook's text it passes on whole, and how it measures it
//!   ([`Harness::hook_limit`]): Claude Code, 10,000 characters; Codex,
//!   about 2,500 tokens, counted as bytes of UTF-8 over 4. The start is cut
//!   to the harness's measure (`nomd_core::context::HookLimit`); the
//!   message's and the command's contexts stay well under either by their
//!   token budgets;
//! - how long a hook may wait for its database ([`Harness::db_wait`]):
//!   Codex gives SessionEnd 3 s at most for all its work, so there every
//!   wait of the hook, to its end, gives up before Codex kills it;
//! - whether nomd's start hook is installed for it, which decides between
//!   the whole guide and a pointer to it in the MCP server's instructions
//!   ([`Harness::start_hook_installed`]): Claude Code's in its settings
//!   (`claude.rs`), Codex's in its `hooks.json` (`codex.rs`), ZCode's in
//!   its `config.json` (`zcode.rs`), Kimi Code's in its plugins
//!   (`kimi.rs`), OpenCode's in the plugin nomd writes (`opencode.rs`);
//!   `nomd mcp --harness <h>` gives the whole guide to every other one;
//! - where the start comes from after a compaction: SessionStart, or in
//!   Kimi Code, which marks it with PostCompact, the next message
//!   ([`Harness::message_brings_start`]);
//! - how the Stop hook keeps the turn going ([`Harness::keep_turn_open`]);
//! - whether its hooks run in every project of the user's
//!   ([`Harness::hooks_every_project`]);
//! - what it does of a subagent: which of the session's hooks it runs for
//!   one too ([`Harness::runs_for_subagents`]), whether its message brings
//!   the guide SubagentStart does not ([`Harness::message_brings_guide`]),
//!   and whether it is a session of its own, to its tool calls and its
//!   shell ([`Harness::subagent_is_session`]) or to the hooks
//!   ([`Harness::child_session`]).
//!
//! Codex's hooks and MCP server are what `nomd init --harness codex`
//! writes, in the project's `.codex/` (`codex.rs`, #649): its CLI, its IDE
//! extension and the ChatGPT desktop app, which runs it, read them. Kimi
//! Code's are in a plugin the user installs, and its server in the
//! project's `.kimi-code/` (`kimi.rs`, #650); ZCode's in the project's
//! `.zcode/` (`zcode.rs`, #652).
//!
//! OpenCode's plugin, which runs the hooks and registers the MCP server, is
//! what `nomd init --harness opencode` writes (`opencode.rs`, #651). DeepSeek
//! Harness (`dsh`, a preview) has nomd's MCP server alone (#656): its bridge
//! for Claude Code's hooks is still experimental, and its configuration is the
//! user's (`~/.dsh`), which `init` does not write but says. It names no
//! session in `_meta` and gives the server none of its `DSH_*` variables: one
//! server, which its conversations share, works in a session of its own. The
//! agent's shell has `DSH_SESSION_ID`.
//!
//! For a harness whose hooks it does not install (DeepSeek Harness),
//! `init --harness <h>` makes the database and says what is left
//! ([`Harness::left_to_do`]). Codex compacts under SessionStart's
//! `compact`, which it runs before the next request to the model, even in
//! the middle of a turn: the start hook opens the new context window there
//! as in Claude Code.
//!
//! The session a command or the MCP server runs in comes from
//! [`SESSION_ENV`]: a variable of nomd's own, which an adapter may set and
//! which wins, then each harness's. A harness started from another's shell
//! inherits that one's variable (#655): of several, a command takes the one
//! whose session was opened last in the database and is still open, usually
//! the inner harness's ([`sessions_from_env`], [`work_in`]), or the first in
//! the list when none is open; the MCP server knows its harness (`--harness`)
//! and passes over the others' ([`Harness::session_env`]). The processes nomd
//! starts (the judges' `claude -p`, the summary) go without any of them
//! ([`without_session`]): they are no session's. A tool call can also name its
//! session in `_meta` ([`session_from_meta`]: [`META_SESSION`] for any
//! harness, Codex's `sessionId` for Codex's server, ZCode's `root_session_id`
//! or `session_id` for ZCode's), which the MCP server works in per call,
//! before the environment's: it joins it while open, and otherwise opens it
//! under that id, or reopens it; one an MCP server opened, the servers that
//! work in it end, the last of them to stop (`mcp/session.rs`, `owners.rs`,
//! #644). Codex's `CODEX_SESSION_ID` (the agent's shell), its `_meta`
//! `sessionId` and its hooks' `session_id` are one id, the root session's,
//! which a subagent shares (`exec_env.rs`, `mcp_tool_call.rs` and
//! `hook_runtime.rs` of Codex rust-v0.178.0, where all three are
//! `Session::session_id`); its `CODEX_THREAD_ID` is a subagent's own, and so
//! is the `threadId` of the `_meta`. The `_meta`'s `callId` is the PreToolUse
//! hook's `tool_use_id` (both the tool call's `call_id`). A real Codex 0.178.0
//! on Windows sent them so, and ran the hooks `init --harness codex` writes
//! (#646); its agent's shell had the hooks' `session_id` as
//! `CODEX_SESSION_ID`, and a subagent's shell had it too, with its own
//! `agent_id` as `CODEX_THREAD_ID` (review of f1a6e3e).
//!
//! A session keeps the harness whose hooks or MCP server opened it, and
//! which of them ([`Harness::hook_opener`], [`Harness::mcp_opener`]): with
//! no session to go by, the MCP server of a harness guesses only among the
//! sessions its harness's hooks opened (#644).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use clap::ValueEnum;
use nomd_core::context::{HookLimit, Shell};
use nomd_core::{Opener, SessionBy};

use crate::hook::Event;

/// An agent harness that runs nomd's hooks and its MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum Harness {
    /// Claude Code: what runs without `--harness`.
    #[default]
    #[value(name = "claude", alias = "claude-code")]
    ClaudeCode,
    /// OpenAI's Codex: its CLI, IDE extension and the ChatGPT desktop app.
    #[value(name = "codex")]
    Codex,
    /// Moonshot's Kimi Code CLI.
    #[value(name = "kimi", alias = "kimi-code")]
    Kimi,
    /// OpenCode 2, through a plugin that runs nomd's hooks.
    #[value(name = "opencode")]
    OpenCode,
    /// Z.ai's ZCode.
    #[value(name = "zcode")]
    ZCode,
    /// DeepSeek Harness, DeepSeek's own agent (`dsh`): nomd's MCP server
    /// alone.
    #[value(name = "dsh")]
    Dsh,
}

/// Where the PreToolUse input has the call's id ([`Harness::call_id_field`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallIdField {
    /// `tool_use_id`, Claude Code's name, which the MCP server gets in
    /// `_meta` (`claudecode/toolUseId`, #254).
    ToolUseId,
    /// `tool_call_id` (Kimi Code).
    ToolCallId,
}

impl Harness {
    /// As written after `--harness`.
    pub fn name(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "claude",
            Harness::Codex => "codex",
            Harness::Kimi => "kimi",
            Harness::OpenCode => "opencode",
            Harness::ZCode => "zcode",
            Harness::Dsh => "dsh",
        }
    }

    /// As people call it.
    pub fn label(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "Claude Code",
            Harness::Codex => "Codex",
            Harness::Kimi => "Kimi Code",
            Harness::OpenCode => "OpenCode",
            Harness::ZCode => "ZCode",
            Harness::Dsh => "DeepSeek Harness",
        }
    }

    /// The tools that run a shell command, given as `tool_input.command`:
    /// before one of them the PreToolUse hook brings the rules the command
    /// triggers (#202); before any other tool it records the call
    /// (`hook::tool_calls::record_call`). One exact name each, as the
    /// PreToolUse input names the tool; a tool missing on a platform never
    /// matches. The command is read as the shell that runs it writes it
    /// ([`Harness::command_shell`], #458).
    pub fn shell_tools(self) -> &'static [&'static str] {
        match self {
            // PowerShell is the main shell on Windows, Bash the other one
            // (#264); Monitor runs a command in the background, its events
            // streamed to the conversation.
            Harness::ClaudeCode => &["Bash", "PowerShell", "Monitor"],
            // Kimi Code's Bash runs Git Bash on Windows.
            Harness::Codex | Harness::Kimi | Harness::ZCode => &["Bash"],
            // OpenCode 2's tool (`bash` in OpenCode 1).
            Harness::OpenCode => &["shell"],
            Harness::Dsh => &["bash", "pwsh"],
        }
    }

    /// The shell that writes a command of `tool`, one of
    /// [`Harness::shell_tools`], as the rules with a command trigger read it
    /// (`hook::tool_calls::command_rules`, #458): Claude Code's PowerShell,
    /// and Codex's `Bash` on Windows, where Codex runs every command with
    /// PowerShell unless the model asks for another shell, which the hook is
    /// not told (`shell_detect.rs` and `unified_exec.rs`, Codex
    /// rust-v0.178.0). Bash everywhere else: Claude Code's Monitor runs in
    /// Bash's environment, Kimi Code's Bash is Git Bash on Windows. OpenCode's
    /// `shell` runs the shell the user has, which its plugin names (`named`,
    /// #651); with none named, PowerShell on Windows, the first OpenCode looks
    /// for there.
    pub fn command_shell(self, tool: &str, named: Option<&str>) -> Shell {
        match (self, tool) {
            (Harness::ClaudeCode, "PowerShell") | (Harness::Dsh, "pwsh") => Shell::PowerShell,
            (Harness::OpenCode, _) => match named {
                Some("pwsh" | "powershell") => Shell::PowerShell,
                None if cfg!(windows) => Shell::PowerShell,
                _ => Shell::Bash,
            },
            (Harness::Codex, _) if cfg!(windows) => Shell::PowerShell,
            _ => Shell::Bash,
        }
    }

    /// The variables of [`SESSION_ENV`] the MCP server of this harness
    /// reads, in that order (#655): nomd's own and the harness's. Another
    /// harness's is inherited from the shell this one was started from, and
    /// names a conversation that is not this server's. ZCode sets Claude
    /// Code's. Claude Code's server reads them all: it is also what another
    /// harness runs when registered without `--harness`.
    fn session_env(self) -> &'static [&'static str] {
        match self {
            Harness::ClaudeCode => &SESSION_ENV,
            Harness::Codex => &["NOMD_SESSION_ID", crate::codex::SESSION_ENV],
            Harness::Kimi => &["NOMD_SESSION_ID", "KIMI_CODE_SESSION_ID"],
            Harness::OpenCode => &["NOMD_SESSION_ID", "OPENCODE_SESSION_ID"],
            Harness::ZCode => &["NOMD_SESSION_ID", "CLAUDE_CODE_SESSION_ID"],
            Harness::Dsh => &["NOMD_SESSION_ID", "DSH_SESSION_ID"],
        }
    }

    /// The session this harness's MCP server runs in, from its environment
    /// ([`Harness::session_env`]).
    pub fn session_from_env(self) -> Option<String> {
        first_in(self.session_env(), |name| std::env::var(name).ok())
    }

    /// Where the PreToolUse input has the call's id.
    pub fn call_id_field(self) -> CallIdField {
        match self {
            Harness::Kimi => CallIdField::ToolCallId,
            _ => CallIdField::ToolUseId,
        }
    }

    /// Where a tool call's `_meta` has the call's id, the PreToolUse hook's
    /// (#254): Claude Code's `claudecode/toolUseId`, which the other
    /// harnesses' servers read as before; Codex's `callId`, the call's
    /// `call_id`, which its PreToolUse gives as `tool_use_id`
    /// (`mcp_tool_call.rs` and `tools/registry.rs`, rust-v0.178.0).
    /// OpenCode sends no call id: the session that makes the call, which
    /// for a subagent is its own, and which its SubagentStart recorded as
    /// the origin of its calls (#651). The main conversation's has no such
    /// record, and is the session itself ([`session_from_meta`]).
    fn meta_call_id(self) -> &'static str {
        match self {
            Harness::Codex => "callId",
            Harness::OpenCode => META_SESSION[0],
            _ => "claudecode/toolUseId",
        }
    }

    /// The call's id in its `_meta` ([`Harness::meta_call_id`]), as the
    /// hook recorded it; one that is not a string is none.
    pub fn call_from_meta(
        self,
        meta: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<String> {
        meta.get(self.meta_call_id())
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    }

    /// What the harness passes on whole of a hook's text, as it measures
    /// it: the room of the start (#244, #649). Codex's; Claude Code's
    /// everywhere else (ZCode copies it; Kimi Code's and OpenCode's are not
    /// known).
    pub fn hook_limit(self) -> HookLimit {
        match self {
            Harness::Codex => HookLimit::Codex,
            _ => HookLimit::ClaudeCode,
        }
    }

    /// How long the hook of `event` waits, from its start, for the locks
    /// on its database, and which of its waits that covers (#476): finding
    /// and opening it, `hook::DB_WAIT`, and its statements after that what
    /// is left, all together (`Store::open_until`). Codex gives SessionEnd
    /// 1 s by default and 3 s at most, which its install asks for
    /// (`codex::SESSION_END_TIMEOUT`), for all its work: there every wait of
    /// the hook, each statement's to its end, ends by
    /// [`CODEX_SESSION_END_WAIT`], and the hook gives up saying why instead
    /// of being killed with nothing said. The session then stays open, as
    /// one whose process died, until a start's `verify` ends it, once it
    /// has been quiet for a day.
    pub fn db_wait(self, event: Event) -> DbWait {
        match (self, event) {
            (Harness::Codex, Event::SessionEnd) => DbWait {
                within: CODEX_SESSION_END_WAIT,
                whole: true,
            },
            _ => DbWait {
                within: crate::hook::DB_WAIT,
                whole: false,
            },
        }
    }

    /// Whether the PreCompact hook's output instructs the compaction's
    /// summary, which nomd's does (#128): Claude Code's. Codex and Kimi Code
    /// only let it stop the compaction or observe it.
    fn pre_compact_instructs(self) -> bool {
        self == Harness::ClaudeCode
    }

    /// The events nomd's hooks cover in this harness, in the order Claude
    /// Code's settings list them: what its install writes. PreCompact only
    /// where it instructs the summary ([`Harness::pre_compact_instructs`]);
    /// SubagentStart and SubagentStop where the harness has them (ZCode has
    /// none); SessionEnd where it has one (ZCode has none). OpenCode's are
    /// the ones its plugin runs; DeepSeek Harness has none. Kimi Code's by
    /// what it does with their output (`kimi.rs`): it drops SubagentStart's
    /// and PreToolUse's, and PostCompact marks what SessionStart's `compact`
    /// does elsewhere.
    pub fn events(self) -> Vec<Event> {
        match self {
            Harness::Kimi => {
                return vec![
                    Event::SessionStart,
                    Event::Prompt,
                    Event::Stop,
                    Event::PostCompact,
                    Event::SessionEnd,
                ];
            }
            Harness::Dsh => return Vec::new(),
            _ => {}
        }
        let subagents = self != Harness::ZCode;
        Event::CLAUDE_CODE
            .into_iter()
            .filter(|e| match e {
                Event::PreCompact => self.pre_compact_instructs(),
                Event::SubagentStart | Event::SubagentStop | Event::SessionEnd => subagents,
                _ => true,
            })
            .collect()
    }

    /// Whether the user's message brings the start its conversation lacks,
    /// whole, instead of saying that it did not come
    /// (`hook::starts::MISSED_START`): Kimi Code runs no SessionStart after a
    /// compaction.
    pub fn message_brings_start(self) -> bool {
        self == Harness::Kimi
    }

    /// Whether nomd's hooks are the user's, run in every project: Kimi
    /// Code's plugin. One with no nomd database is then no mistake to tell
    /// of.
    pub fn hooks_every_project(self) -> bool {
        self == Harness::Kimi
    }

    /// Whether the harness runs the hook of `event`, one of the session's,
    /// for a subagent too, with its `agent_id`: Codex and Kimi Code run the
    /// message's in a subagent's conversation, on what the agent that
    /// started it wrote (#649, #650); Kimi Code also runs Stop and
    /// PostCompact, whose turn and context window are the subagent's then,
    /// not the session's (#650).
    pub fn runs_for_subagents(self, event: Event) -> bool {
        match event {
            Event::Prompt => matches!(self, Harness::Codex | Harness::Kimi),
            Event::Stop | Event::PostCompact => self == Harness::Kimi,
            _ => false,
        }
    }

    /// Whether the first message of a subagent's conversation brings it the
    /// guide: Kimi Code drops what SubagentStart says (`kimi.rs`).
    pub fn message_brings_guide(self) -> bool {
        self == Harness::Kimi
    }

    /// Whether a subagent is a session of its own whose id is all its MCP
    /// calls and its shell have, the hooks naming its parent's (OpenCode,
    /// #651).
    pub fn subagent_is_session(self) -> bool {
        self == Harness::OpenCode
    }

    /// Whether the hooks' session `session` is a subagent's, which is a
    /// session of its own in ZCode ([`crate::zcode::child_session`]).
    pub fn child_session(self, session: &str) -> bool {
        self == Harness::ZCode && crate::zcode::child_session(session)
    }

    /// The Stop hook's output that keeps the turn going, with `reason` for
    /// the agent: `decision: block`, which Kimi Code does not read
    /// (`runHook.ts`: only exit 2 or `permissionDecision: deny`).
    pub fn keep_turn_open(self, reason: &str) -> serde_json::Value {
        match self {
            Harness::Kimi => serde_json::json!({"hookSpecificOutput": {
                "hookEventName": Event::Stop.name(),
                "permissionDecision": "deny",
                "permissionDecisionReason": reason,
            }}),
            _ => serde_json::json!({"decision": "block", "reason": reason}),
        }
    }

    /// Whether `prompt` is a message the harness wrote itself, not the
    /// user (#147): it gets no context and is not the session's last
    /// request. Only Claude Code's are known (`claude::automatic`).
    pub fn automatic(self, prompt: &str) -> bool {
        self == Harness::ClaudeCode && crate::claude::automatic(prompt)
    }

    /// Whether the harness's transcript (`transcript_path`) is in Claude
    /// Code's format, the one the summarizer reads (`summary.rs`). Only
    /// such a transcript is noted: a session of another harness that ends
    /// without a handoff keeps its draft as one.
    pub fn claude_transcript(self) -> bool {
        self == Harness::ClaudeCode
    }

    /// The arguments of the hook of `event`: `hook <event>` for Claude Code,
    /// `hook --harness <h> <event>` for the others, the harness before the
    /// event, so that a nomd from before `--harness` fails without blocking
    /// (module doc); after it, the hook is refused.
    pub fn hook_args(self, event: Event) -> Vec<&'static str> {
        match self {
            Harness::ClaudeCode => vec!["hook", event.arg()],
            h => vec!["hook", "--harness", h.name(), event.arg()],
        }
    }

    /// Who opens a session from this harness's hooks: kept with the
    /// session, so that its hooks end it and only this harness's MCP server
    /// guesses it (#644, `Store::join_or_start_session`).
    pub fn hook_opener(self) -> Opener<'static> {
        Opener {
            harness: self.name(),
            by: SessionBy::Hook,
        }
    }

    /// Who opens a session from this harness's MCP server (`nomd mcp
    /// --harness <h>`): under the id a call's `_meta` names, or one of its
    /// own; the servers that work in it end it (#317, #644).
    pub fn mcp_opener(self) -> Opener<'static> {
        Opener {
            harness: self.name(),
            by: SessionBy::Mcp,
        }
    }

    /// Whether nomd's SessionStart hook runs in this harness for the
    /// worktree at `root`: then the MCP server's instructions only point to
    /// the guide, which the start brings (#82). Claude Code's in its
    /// settings (`claude::start_hook_installed`), Codex's in its `hooks.json`
    /// (`codex::start_hook_installed`), ZCode's in its `config.json`
    /// (`zcode::start_hook_installed`), Kimi Code's in the user's plugins
    /// (`kimi::start_hook_installed`), OpenCode's in nomd's plugin
    /// (`opencode::start_hook_installed`): this nomd installs no other's.
    pub fn start_hook_installed(self, root: &Path) -> bool {
        match self {
            Harness::ClaudeCode => crate::claude::start_hook_installed(root),
            Harness::Codex => crate::codex::start_hook_installed(root),
            Harness::Kimi => crate::kimi::start_hook_installed(),
            Harness::ZCode => crate::zcode::start_hook_installed(root),
            Harness::OpenCode => crate::opencode::start_hook_installed(root),
            Harness::Dsh => false,
        }
    }

    /// What `nomd init --harness <h>` says of a harness whose hooks this
    /// nomd does not install (DeepSeek Harness): how nomd works there
    /// meanwhile, and what the user does. `None` for the others, whose setup
    /// says it.
    pub fn left_to_do(self) -> Option<String> {
        (self == Harness::Dsh).then(|| DSH_LEFT.to_owned())
    }
}

/// The user's folder, where a harness keeps what serves every project of
/// theirs: `USERPROFILE` (Windows), or `HOME`.
pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// What `init --harness dsh` leaves to the user (#656): the MCP server's row
/// in dsh's own YAML, which is the user's, for every project of theirs. As
/// dsh 0.4.0-alpha.1 documents its MCP client. The server starts in the
/// folder dsh runs in, whose database it then finds; of the environment, dsh
/// keeps from it the names with KEY, TOKEN, SECRET or PASSWORD.
const DSH_LEFT: &str = "\
DeepSeek Harness: there nomd works through its MCP server alone (no context per message, no \
handoff asked for at the end of a turn). Register it in ~/.dsh/cordis.patch.yml ($DSH_HOME, if \
you set it), beside what the file already has, then start dsh again in the project's folder:
- insert:
    - id: mcp-nomd
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: nomd
        transport: stdio
        command: nomd
        args: ['mcp', '--harness', 'dsh']
        cwd: !!js process.cwd()
With TypeSafe AI's judge, also under config, since dsh keeps keys from the server:
        env:
          TYPESAFE_API_KEY: !!js process.env.TYPESAFE_API_KEY";

/// How long a hook waits for the locks on its database
/// ([`Harness::db_wait`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbWait {
    /// From the hook's start.
    pub within: Duration,
    /// Whether every wait of the hook ends by then, each statement's once
    /// the database is open too (`db::open_within`); otherwise finding and
    /// opening it end by then, and its statements' waits add up to what is
    /// left (`Store::open_until`), whatever the hook does between them.
    pub whole: bool,
}

/// How long Codex's SessionEnd hook waits for its database, all its waits
/// together ([`Harness::db_wait`]): under the 3 s Codex gives it, with room
/// for the process to start, for git and for the statements that wait for
/// nothing.
const CODEX_SESSION_END_WAIT: Duration = Duration::from_secs(2);

/// The environment variables that give the session of the agent that runs
/// a nomd command or the MCP server, in the order they are read
/// ([`session_from_env`]): nomd's own, which its adapters set and which
/// wins; then Claude Code's (which ZCode also sets), Kimi Code's,
/// OpenCode's, Codex's and DeepSeek Harness's. Each is the id the harness's hooks get as
/// `session_id`: Codex's `CODEX_SESSION_ID` the root session's, which a
/// subagent shares, as its hooks give it (module doc; its
/// `CODEX_THREAD_ID` is a subagent's own), seen so in a real Codex's
/// shell, the root's and a subagent's. Codex gives it to the commands the
/// agent runs, not to the MCP server, which takes the session from each
/// call's `_meta`. A Codex started from a Claude Code session's shell
/// passes that one's `CLAUDE_CODE_SESSION_ID` on too: its agent's nomd
/// works in the session opened last of the two ([`work_in`], #655), and is
/// taken for Codex's agent's when that is Codex's (`codex::in_shell`, #663).
pub const SESSION_ENV: [&str; 6] = [
    "NOMD_SESSION_ID",
    "CLAUDE_CODE_SESSION_ID",
    "KIMI_CODE_SESSION_ID",
    "OPENCODE_SESSION_ID",
    crate::codex::SESSION_ENV,
    "DSH_SESSION_ID",
];

/// The session this command works in, once chosen among several
/// ([`work_in`]).
static CHOSEN: OnceLock<String> = OnceLock::new();

/// The session this command runs in, from its environment: the one chosen
/// among those it names ([`work_in`]), or before that, and when none of
/// them is open, the first of [`SESSION_ENV`]. The MCP server's is
/// [`Harness::session_from_env`].
pub fn session_from_env() -> Option<String> {
    CHOSEN
        .get()
        .cloned()
        .or_else(|| session_in(|name| std::env::var(name).ok()))
}

/// The sessions this command's environment names, in [`SESSION_ENV`]'s
/// order ([`sessions_in`]).
pub fn sessions_from_env() -> Vec<String> {
    sessions_in(|name| std::env::var(name).ok())
}

/// From here on, this command works in `session`, one of
/// [`sessions_from_env`]: what asks later ([`session_from_env`],
/// `codex::in_shell`) gets the same answer. The first choice stays.
pub fn work_in(session: &str) {
    let _ = CHOSEN.set(session.to_owned());
}

/// The sessions `var` names, each once: nomd's own variable alone when it
/// has text (an adapter's word on the session), otherwise every harness's.
fn sessions_in(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let (own, harnesses) = SESSION_ENV.split_at(1);
    if let Some(session) = first_in(own, &var) {
        return vec![session];
    }
    let mut sessions = Vec::new();
    for name in harnesses {
        if let Some(session) = first_in(&[*name], &var)
            && !sessions.contains(&session)
        {
            sessions.push(session);
        }
    }
    sessions
}

/// Whether this command runs in DeepSeek Harness's shell: the session comes
/// from its variable, the last of [`SESSION_ENV`]. No hook of nomd's opens
/// a session there (#656), so one that is open is another harness's.
pub fn in_dsh() -> bool {
    dsh_in(|name| std::env::var(name).ok())
}

/// [`in_dsh`], with the environment in `var`.
fn dsh_in(var: impl Fn(&str) -> Option<String>) -> bool {
    first_in(&["DSH_SESSION_ID"], &var).is_some() && first_in(&SESSION_ENV[..5], &var).is_none()
}

/// The value of the first of [`SESSION_ENV`] that `var` gives with text,
/// trimmed. One set but blank is passed over.
pub(crate) fn session_in(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    first_in(&SESSION_ENV, var)
}

/// [`session_in`] among `names`.
fn first_in(names: &[&str], var: impl Fn(&str) -> Option<String>) -> Option<String> {
    names.iter().find_map(|name| {
        var(name)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    })
}

/// `cmd` without any of [`SESSION_ENV`]: a process nomd starts (a judge's
/// `claude -p`, the summary) is no session's, and a nomd it ran would join
/// the one that started it.
pub fn without_session(cmd: &mut Command) -> &mut Command {
    for name in SESSION_ENV {
        cmd.env_remove(name);
    }
    cmd
}

/// Where a harness names, in a tool call's `_meta`, the session that makes
/// it, in the order they are read for any harness
/// ([`session_from_meta`]): OpenCode's (documented) and ChatGPT's
/// (`openai/session`).
const META_SESSION: [&str; 2] = ["ai.opencode/sessionID", "openai/session"];

/// Where Codex names the call's session in `_meta`: `sessionId`, its hooks'
/// `session_id` (module doc). A name that general is read only for Codex's
/// server (`nomd mcp --harness codex`), before [`META_SESSION`]. Codex also
/// sends it inside `x-codex-turn-metadata`, which is not read.
const CODEX_META_SESSION: &str = "sessionId";

/// Where ZCode names the call's session in `_meta` (`mcpRequestMeta` of its
/// MCP adapter): the root session's, which a subagent's call has besides
/// its own `session_id`, then the session's. Names that general are read
/// only for ZCode's server.
const ZCODE_META_SESSION: [&str; 2] = ["root_session_id", "session_id"];

/// The session a tool call's `_meta` names, for the server of `harness`
/// (Codex's [`CODEX_META_SESSION`] for Codex and [`ZCODE_META_SESSION`] for
/// ZCode, then [`META_SESSION`]), trimmed; a key with no text, or with no
/// string, names none.
pub fn session_from_meta(
    meta: &serde_json::Map<String, serde_json::Value>,
    harness: Harness,
) -> Option<String> {
    let own: &[&str] = match harness {
        Harness::Codex => &[CODEX_META_SESSION],
        Harness::ZCode => &ZCODE_META_SESSION,
        _ => &[],
    };
    own.iter()
        .chain(&META_SESSION)
        .find_map(|key| text_at(meta, key))
}

/// The subagent a tool call's `_meta` names, in the session of
/// [`session_from_meta`]: in ZCode, whose subagent is a session of its own,
/// the `session_id` that is not the root's.
pub fn agent_from_meta(
    meta: &serde_json::Map<String, serde_json::Value>,
    harness: Harness,
) -> Option<String> {
    if harness != Harness::ZCode {
        return None;
    }
    let [root, own] = ZCODE_META_SESSION.map(|key| text_at(meta, key));
    own.filter(|own| root.is_some_and(|root| root != *own))
}

/// The text at `key` of `meta`, trimmed: none when it is not a string or
/// has no text.
fn text_at(meta: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    meta.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// #648: the session comes from the first variable of the list that has
    /// text, in the list's order, whichever others are set.
    #[test]
    fn the_session_comes_from_the_first_variable_set_in_order() {
        let env = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            session_in(move |name| {
                pairs
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
            })
        };
        let all = [
            ("DSH_SESSION_ID", "dsh"),
            ("CODEX_SESSION_ID", "cx"),
            ("OPENCODE_SESSION_ID", "oc"),
            ("KIMI_CODE_SESSION_ID", "kimi"),
            ("CLAUDE_CODE_SESSION_ID", "cc"),
            ("NOMD_SESSION_ID", "nomd"),
        ];
        assert_eq!(env(&all).as_deref(), Some("nomd"));
        assert_eq!(env(&all[..5]).as_deref(), Some("cc"));
        assert_eq!(env(&all[..4]).as_deref(), Some("kimi"));
        assert_eq!(env(&all[..3]).as_deref(), Some("oc"));
        assert_eq!(env(&all[..2]).as_deref(), Some("cx"));
        assert_eq!(env(&all[..1]).as_deref(), Some("dsh"));
        assert_eq!(env(&[]), None);
        // Blank is not set; the id is trimmed, as the database keeps it.
        assert_eq!(
            env(&[
                ("NOMD_SESSION_ID", " \t"),
                ("KIMI_CODE_SESSION_ID", " k1\n")
            ])
            .as_deref(),
            Some("k1")
        );
        // Codex's (#649), not a subagent's thread.
        assert_eq!(
            env(&[("CODEX_THREAD_ID", "t"), ("CODEX_SESSION_ID", "cx")]).as_deref(),
            Some("cx")
        );
        assert_eq!(env(&[("CODEX_THREAD_ID", "t")]), None);
        assert_eq!(SESSION_ENV[0], "NOMD_SESSION_ID");
        // #656: DeepSeek Harness's shell only with no other's session.
        assert_eq!(SESSION_ENV[5], "DSH_SESSION_ID");
        let only = |set: &'static [&'static str]| {
            dsh_in(move |name| set.contains(&name).then(|| "s".to_owned()))
        };
        assert!(only(&["DSH_SESSION_ID"]));
        assert!(!only(&["DSH_SESSION_ID", "CLAUDE_CODE_SESSION_ID"]));
        assert!(!only(&[]));
    }

    /// #655: every session the environment names, in the list's order, each
    /// once; nomd's own variable alone.
    #[test]
    fn the_environment_names_several_sessions() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            sessions_in(move |name| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| (*v).to_owned())
            })
        };
        assert_eq!(
            env(&[
                ("CODEX_SESSION_ID", "cc"),
                ("KIMI_CODE_SESSION_ID", " k1\n"),
                ("OPENCODE_SESSION_ID", " "),
                ("CLAUDE_CODE_SESSION_ID", "cc"),
                ("NOMD_SESSION_ID", ""),
            ]),
            ["cc", "k1"]
        );
        let own = env(&[("CLAUDE_CODE_SESSION_ID", "cc"), ("NOMD_SESSION_ID", "n")]);
        assert_eq!(own, ["n"]);
        assert!(env(&[]).is_empty());
    }

    /// #648: the processes nomd starts go without every variable of the
    /// list, not only Claude Code's.
    #[test]
    fn a_child_goes_without_every_session_variable() {
        let mut cmd = nomd_core::process::command("x");
        cmd.env("CLAUDE_CODE_SESSION_ID", "cc");
        without_session(&mut cmd);
        assert_removed(&cmd);
    }

    /// Every one of [`SESSION_ENV`] is removed from `cmd`'s environment.
    pub(crate) fn assert_removed(cmd: &Command) {
        let envs: Vec<(String, bool)> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.is_none()))
            .collect();
        for name in SESSION_ENV {
            assert!(
                envs.iter().any(|(k, removed)| k == name && *removed),
                "{name} reaches the child: {envs:?}"
            );
        }
    }

    /// #648: OpenCode's session in `_meta`, then ChatGPT's; Claude Code's
    /// call id is no session, and a key without text names none. #649:
    /// Codex's `sessionId`, first, for Codex's server only.
    #[test]
    fn a_calls_meta_names_its_session() {
        let codex =
            |v: serde_json::Value| session_from_meta(v.as_object().unwrap(), Harness::Codex);
        let codexs = json!({"sessionId": " 019b-cx ", "threadId": "t", "callId": "call_1",
                            "x-codex-turn-metadata": {"session_id": "019b-cx", "turn_id": "1"}});
        assert_eq!(codex(codexs.clone()).as_deref(), Some("019b-cx"));
        assert_eq!(
            codex(json!({"sessionId": "cx", "ai.opencode/sessionID": "ses_1"})).as_deref(),
            Some("cx")
        );
        assert_eq!(
            codex(json!({"sessionId": "", "openai/session": "chat"})).as_deref(),
            Some("chat")
        );
        for h in [Harness::ClaudeCode, Harness::OpenCode, Harness::Kimi] {
            assert_eq!(session_from_meta(codexs.as_object().unwrap(), h), None);
        }
        assert_eq!(
            codex(json!({"threadId": "t", "x-codex-turn-metadata": {"session_id": "cx"}})),
            None
        );
        let meta = |v: serde_json::Value| {
            let m = v.as_object().unwrap().clone();
            let seen = session_from_meta(&m, Harness::OpenCode);
            assert_eq!(seen, session_from_meta(&m, Harness::ClaudeCode));
            seen
        };
        assert_eq!(
            meta(json!({"ai.opencode/sessionID": "ses_1", "progressToken": 1})).as_deref(),
            Some("ses_1")
        );
        assert_eq!(
            meta(json!({"openai/session": " v1/abc "})).as_deref(),
            Some("v1/abc")
        );
        assert_eq!(
            meta(json!({"openai/session": "chat", "ai.opencode/sessionID": "ses_2"})).as_deref(),
            Some("ses_2")
        );
        assert_eq!(
            meta(json!({"ai.opencode/sessionID": "", "openai/session": "chat"})).as_deref(),
            Some("chat")
        );
        for none in [
            json!({"claudecode/toolUseId": "toolu_1"}),
            json!({"ai.opencode/sessionID": 7}),
            json!({"ai.opencode/sessionID": "  "}),
            json!({"x-codex-turn-metadata": {"session_id": "cx"}}),
            json!({"sessionId": "cx"}),
            json!({}),
        ] {
            assert_eq!(meta(none.clone()), None, "{none}");
        }
    }

    /// #652: ZCode's session in `_meta` is the root's, and a subagent's own
    /// is its agent; for ZCode's server only.
    #[test]
    fn a_zcode_call_names_its_session_and_its_subagent() {
        let sub = json!({"session_id": "sess_subagent_1", "root_session_id": "sess_a"});
        let sub = sub.as_object().unwrap();
        assert_eq!(
            session_from_meta(sub, Harness::ZCode).as_deref(),
            Some("sess_a")
        );
        assert_eq!(
            agent_from_meta(sub, Harness::ZCode).as_deref(),
            Some("sess_subagent_1")
        );
        assert_eq!(session_from_meta(sub, Harness::ClaudeCode), None);
        assert_eq!(agent_from_meta(sub, Harness::ClaudeCode), None);
        for main in [
            json!({"session_id": "sess_a"}),
            json!({"session_id": "sess_a", "root_session_id": "sess_a"}),
        ] {
            let main = main.as_object().unwrap();
            assert_eq!(
                session_from_meta(main, Harness::ZCode).as_deref(),
                Some("sess_a")
            );
            assert_eq!(agent_from_meta(main, Harness::ZCode), None);
        }
    }

    /// #649: the call's id in `_meta` is Claude Code's key for every server
    /// but Codex's, which reads `callId`, and OpenCode's, which reads the
    /// session that makes the call (#651).
    #[test]
    fn a_calls_meta_has_its_id_where_its_harness_puts_it() {
        let meta = json!({"claudecode/toolUseId": "toolu_1", "callId": "call_1"});
        let meta = meta.as_object().unwrap();
        assert_eq!(
            Harness::Codex.call_from_meta(meta).as_deref(),
            Some("call_1")
        );
        for h in [Harness::ClaudeCode, Harness::Kimi, Harness::ZCode] {
            assert_eq!(h.call_from_meta(meta).as_deref(), Some("toolu_1"), "{h:?}");
        }
        assert_eq!(Harness::OpenCode.call_from_meta(meta), None);
        let child = json!({"ai.opencode/sessionID": "ses_c"});
        assert_eq!(
            Harness::OpenCode
                .call_from_meta(child.as_object().unwrap())
                .as_deref(),
            Some("ses_c")
        );
        let odd = json!({"callId": 7});
        assert_eq!(
            Harness::Codex.call_from_meta(odd.as_object().unwrap()),
            None
        );
    }

    /// #649: Codex's `Bash` runs PowerShell on Windows; Claude Code's
    /// `PowerShell` is PowerShell everywhere; every other tool is Bash. The
    /// start goes by Codex's measure in Codex, and its SessionEnd waits
    /// less than Codex gives it.
    #[test]
    fn each_harness_has_its_shell_its_measure_and_its_wait() {
        let windows = if cfg!(windows) {
            Shell::PowerShell
        } else {
            Shell::Bash
        };
        assert_eq!(Harness::Codex.command_shell("Bash", None), windows);
        assert_eq!(
            Harness::ClaudeCode.command_shell("PowerShell", None),
            Shell::PowerShell
        );
        // OpenCode's plugin names the shell (#651).
        for (named, shell) in [
            (None, windows),
            (Some("pwsh"), Shell::PowerShell),
            (Some("powershell"), Shell::PowerShell),
            (Some("bash"), Shell::Bash),
            (Some("zsh"), Shell::Bash),
        ] {
            assert_eq!(
                Harness::OpenCode.command_shell("shell", named),
                shell,
                "{named:?}"
            );
        }
        assert_eq!(Harness::Dsh.command_shell("pwsh", None), Shell::PowerShell);
        for (h, tool) in [
            (Harness::ClaudeCode, "Bash"),
            (Harness::ClaudeCode, "Monitor"),
            (Harness::Kimi, "Bash"),
            (Harness::ZCode, "Bash"),
            (Harness::Dsh, "bash"),
            (Harness::Kimi, "PowerShell"),
        ] {
            assert_eq!(h.command_shell(tool, None), Shell::Bash, "{h:?} {tool}");
        }
        assert_eq!(Harness::Codex.hook_limit(), HookLimit::Codex);
        for h in [
            Harness::ClaudeCode,
            Harness::Kimi,
            Harness::OpenCode,
            Harness::ZCode,
        ] {
            assert_eq!(h.hook_limit(), HookLimit::ClaudeCode, "{h:?}");
        }
        // Codex's SessionEnd: all its waits, under Codex's limit.
        let end = Harness::Codex.db_wait(Event::SessionEnd);
        assert!(end.within < Duration::from_secs(crate::codex::SESSION_END_TIMEOUT));
        assert_eq!(
            end,
            DbWait {
                within: CODEX_SESSION_END_WAIT,
                whole: true
            }
        );
        for (h, e) in [
            (Harness::Codex, Event::Prompt),
            (Harness::Codex, Event::SessionStart),
            (Harness::ClaudeCode, Event::SessionEnd),
            (Harness::Kimi, Event::SessionEnd),
        ] {
            assert_eq!(
                h.db_wait(e),
                DbWait {
                    within: crate::hook::DB_WAIT,
                    whole: false
                },
                "{h:?} {e:?}"
            );
        }
    }

    /// #648: the harness goes before the event (a nomd from before it then
    /// fails without blocking); Claude Code's hook keeps its words.
    #[test]
    fn a_harness_is_named_before_the_event() {
        assert_eq!(
            Harness::ClaudeCode.hook_args(Event::Prompt),
            ["hook", "prompt"]
        );
        assert_eq!(
            Harness::Kimi.hook_args(Event::Prompt),
            ["hook", "--harness", "kimi", "prompt"]
        );
        for h in Harness::value_variants() {
            let name = h.to_possible_value().unwrap();
            assert_eq!(name.get_name(), h.name());
            assert_eq!(Harness::from_str(h.name(), false), Ok(*h));
        }
        assert_eq!(
            Harness::from_str("claude-code", false),
            Ok(Harness::ClaudeCode)
        );
        assert_eq!(Harness::default(), Harness::ClaudeCode);
    }

    /// #648: what each harness's hooks cover: Claude Code's are the eight
    /// `init --hooks` installs; PreCompact only where it instructs the
    /// summary; no subagent events nor SessionEnd where there are none.
    #[test]
    fn each_harness_has_its_events() {
        assert_eq!(Harness::ClaudeCode.events(), Event::CLAUDE_CODE);
        let core = [
            Event::SessionStart,
            Event::Prompt,
            Event::Stop,
            Event::PreToolUse,
        ];
        let with_subagents = [
            Event::SessionStart,
            Event::Prompt,
            Event::Stop,
            Event::PreToolUse,
            Event::SubagentStart,
            Event::SubagentStop,
            Event::SessionEnd,
        ];
        assert_eq!(Harness::Codex.events(), with_subagents);
        assert_eq!(
            Harness::Kimi.events(),
            [
                Event::SessionStart,
                Event::Prompt,
                Event::Stop,
                Event::PostCompact,
                Event::SessionEnd,
            ]
        );
        assert_eq!(Harness::OpenCode.events(), with_subagents);
        assert_eq!(Harness::Dsh.events(), []);
        assert_eq!(Harness::ZCode.events(), core);
    }

    /// #648: Claude Code's automatic messages are its own: another
    /// harness's message that begins the same way is the user's.
    #[test]
    fn only_claude_codes_messages_are_known_as_automatic() {
        let report = "<task-notification> the build passed";
        assert!(Harness::ClaudeCode.automatic(report));
        for h in [
            Harness::Codex,
            Harness::Kimi,
            Harness::OpenCode,
            Harness::ZCode,
        ] {
            assert!(!h.automatic(report), "{h:?}");
            assert!(!h.claude_transcript(), "{h:?}");
        }
        let dsh = Harness::Dsh.left_to_do().unwrap();
        assert!(dsh.contains("args: ['mcp', '--harness', 'dsh']"), "{dsh}");
        assert!(Harness::ClaudeCode.claude_transcript());
        // Their hooks this nomd installs (#649 to #652).
        for h in [
            Harness::ClaudeCode,
            Harness::Codex,
            Harness::Kimi,
            Harness::OpenCode,
            Harness::ZCode,
        ] {
            assert_eq!(h.left_to_do(), None, "{h:?}");
        }
    }
}

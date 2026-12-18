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
//!   `tool_input.command`;
//! - where the PreToolUse input has the call's id ([`Harness::call_id`]):
//!   `tool_use_id`, or `tool_call_id` in Kimi Code;
//! - which messages the harness writes itself ([`Harness::automatic`]):
//!   only Claude Code's are known;
//! - whether its transcript is in Claude Code's format, which the
//!   summarizer reads ([`Harness::claude_transcript`]): elsewhere the
//!   session's draft stays its handoff;
//! - the events its hooks cover ([`Harness::events`]): PreCompact only
//!   where its output instructs the compaction's summary (Claude Code), and
//!   SubagentStart, SubagentStop and SessionEnd only where the harness has
//!   them;
//! - whether nomd's start hook is installed for it, which decides between
//!   the whole guide and a pointer to it in the MCP server's instructions
//!   ([`Harness::start_hook_installed`]): only Claude Code's is looked for,
//!   since this nomd installs no other's, so `nomd mcp --harness <h>` gives
//!   the whole guide to every other one.
//!
//! Left to each harness's integration, with the code that reads them:
//! where SessionStart does not come after a compaction (Kimi Code), an
//! event that marks it (PostCompact, #650); the `additionalContext` limit
//! and the SessionEnd deadline Codex puts on a hook, which its install
//! writes (`additionalContextLimit`, 3 s, #649); where each harness keeps
//! its hooks, and what `nomd init --harness <h>` writes there (#649 to
//! #652). Until then `init --harness <h>` makes the database and says what
//! is left ([`Harness::left_to_do`]).
//!
//! The session a command or the MCP server runs in comes from the first of
//! [`SESSION_ENV`] set ([`session_from_env`]), in that order: a variable
//! of nomd's own, which adapters (OpenCode's plugin) set, then each
//! harness's. A harness started from another's shell inherits that one's
//! variable: the first in the list wins, so an adapter sets the neutral
//! one. The processes nomd starts (the judges' `claude -p`, the summary)
//! go without any of them ([`without_session`]): they are no session's.
//! A tool call can also name its session in `_meta` ([`META_SESSION`]),
//! which the MCP server works in per call, before the environment's: it
//! joins it while open, and otherwise opens it under that id, or reopens
//! it; one an MCP server opened, the servers that work in it end, the last
//! of them to stop (`mcp.rs`, `owners.rs`, #644).
//!
//! A session keeps the harness whose hooks or MCP server opened it, and
//! which of them ([`Harness::hook_opener`], [`Harness::mcp_opener`]): with
//! no session to go by, the MCP server of a harness guesses only among the
//! sessions its harness's hooks opened (#644).

use std::path::Path;
use std::process::Command;

use clap::ValueEnum;
use nomd_core::{OpenedBy, Opener};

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
}

/// Where the PreToolUse input has the call's id ([`Harness::call_id`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallId {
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
        }
    }

    /// The tools that run a shell command, given as `tool_input.command`:
    /// before one of them the PreToolUse hook brings the rules the command
    /// triggers (#202); before any other tool it records the call
    /// (`hook::record_call`). One exact name each, as the PreToolUse input
    /// names the tool; a tool missing on a platform never matches. The
    /// command is read as Bash writes it, but for Claude Code's PowerShell
    /// (`hook::command_rules`, #458).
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
        }
    }

    /// Where the PreToolUse input has the call's id.
    pub fn call_id(self) -> CallId {
        match self {
            Harness::Kimi => CallId::ToolCallId,
            _ => CallId::ToolUseId,
        }
    }

    /// Whether the PreCompact hook's output instructs the compaction's
    /// summary, which nomd's does (#128): Claude Code's. Codex and Kimi Code
    /// only let it stop the compaction or observe it.
    pub fn pre_compact_instructs(self) -> bool {
        self == Harness::ClaudeCode
    }

    /// The events nomd's hooks cover in this harness, in the order Claude
    /// Code's settings list them: what its install writes. PreCompact only
    /// where it instructs the summary ([`Harness::pre_compact_instructs`]);
    /// SubagentStart and SubagentStop where the harness has them (an
    /// OpenCode subagent is a session of its own, and ZCode has none);
    /// SessionEnd where it has one (OpenCode's plugin and ZCode have none
    /// of nomd's).
    pub fn events(self) -> Vec<Event> {
        let subagents = matches!(self, Harness::ClaudeCode | Harness::Codex | Harness::Kimi);
        Event::ALL
            .into_iter()
            .filter(|e| match e {
                Event::PreCompact => self.pre_compact_instructs(),
                Event::SubagentStart | Event::SubagentStop | Event::SessionEnd => subagents,
                _ => true,
            })
            .collect()
    }

    /// Whether `prompt` is a message the harness wrote itself, not the
    /// user (#147): it gets no context and is not the session's last
    /// request. Only Claude Code's are known (`hook::automatic`).
    pub fn automatic(self, prompt: &str) -> bool {
        self == Harness::ClaudeCode && crate::hook::automatic(prompt)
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
            by: OpenedBy::Hook,
        }
    }

    /// Who opens a session from this harness's MCP server (`nomd mcp
    /// --harness <h>`): under the id a call's `_meta` names, or one of its
    /// own; the servers that work in it end it (#317, #644).
    pub fn mcp_opener(self) -> Opener<'static> {
        Opener {
            harness: self.name(),
            by: OpenedBy::Mcp,
        }
    }

    /// Whether nomd's SessionStart hook runs in this harness for the
    /// worktree at `root`: then the MCP server's instructions only point to
    /// the guide, which the start brings (#82). Only Claude Code's is looked
    /// for (`hook::start_hook_installed`): this nomd installs no other's.
    pub fn start_hook_installed(self, root: &Path) -> bool {
        match self {
            Harness::ClaudeCode => crate::hook::start_hook_installed(root),
            Harness::Codex | Harness::Kimi | Harness::OpenCode | Harness::ZCode => false,
        }
    }

    /// What `nomd init --harness <h>` says of a harness whose hooks this
    /// nomd does not install (every one but Claude Code): how nomd works
    /// there meanwhile, and what the user does. `None` for Claude Code,
    /// whose hooks it installs.
    pub fn left_to_do(self) -> Option<String> {
        if self == Harness::ClaudeCode {
            return None;
        }
        let (label, name) = (self.label(), self.name());
        Some(format!(
            "{label}: this nomd does not install its hooks for {label} yet, so there nomd works \
             through its MCP server alone (no context per message, no handoff asked for at the \
             end of a turn). Register in {label} a stdio MCP server named nomd that runs `nomd \
             mcp --harness {name}`, then start a new session."
        ))
    }
}

/// The environment variables that give the session of the agent that runs
/// a nomd command or the MCP server, in the order they are read
/// ([`session_from_env`]): nomd's own, which its adapters set and which
/// wins; then Claude Code's (which ZCode also sets), Kimi Code's and
/// OpenCode's. Each is the id the harness's hooks get as `session_id`.
/// Codex's `CODEX_SESSION_ID` joins the list once a real Codex shows it is
/// that id (#649); its `CODEX_THREAD_ID` is a subagent's.
pub const SESSION_ENV: [&str; 4] = [
    "NOMD_SESSION_ID",
    "CLAUDE_CODE_SESSION_ID",
    "KIMI_CODE_SESSION_ID",
    "OPENCODE_SESSION_ID",
];

/// The session this process runs in, from its environment ([`SESSION_ENV`]).
pub fn session_from_env() -> Option<String> {
    session_in(|name| std::env::var(name).ok())
}

/// The value of the first of [`SESSION_ENV`] that `var` gives with text,
/// trimmed. One set but blank is passed over.
fn session_in(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    SESSION_ENV.iter().find_map(|name| {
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
/// it, in the order they are read ([`session_from_meta`]): OpenCode's
/// (documented) and ChatGPT's (`openai/session`). Codex's, in
/// `x-codex-turn-metadata`, once a real Codex shows it is its hooks'
/// `session_id` (#649).
pub const META_SESSION: [&str; 2] = ["ai.opencode/sessionID", "openai/session"];

/// The session a tool call's `_meta` names ([`META_SESSION`]), trimmed; a
/// key with no text, or with no string, names none.
pub fn session_from_meta(meta: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    META_SESSION.iter().find_map(|key| {
        meta.get(*key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    })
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
            ("OPENCODE_SESSION_ID", "oc"),
            ("KIMI_CODE_SESSION_ID", "kimi"),
            ("CLAUDE_CODE_SESSION_ID", "cc"),
            ("NOMD_SESSION_ID", "nomd"),
        ];
        assert_eq!(env(&all).as_deref(), Some("nomd"));
        assert_eq!(env(&all[..3]).as_deref(), Some("cc"));
        assert_eq!(env(&all[..2]).as_deref(), Some("kimi"));
        assert_eq!(env(&all[..1]).as_deref(), Some("oc"));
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
        // Not in the list yet (#649), nor a subagent's.
        assert_eq!(
            env(&[("CODEX_SESSION_ID", "cx"), ("CODEX_THREAD_ID", "t")]),
            None
        );
        assert_eq!(SESSION_ENV[0], "NOMD_SESSION_ID");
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
    /// call id is no session, and a key without text names none.
    #[test]
    fn a_calls_meta_names_its_session() {
        let meta = |v: serde_json::Value| session_from_meta(v.as_object().unwrap());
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
            json!({}),
        ] {
            assert_eq!(meta(none.clone()), None, "{none}");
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
        assert_eq!(Harness::ClaudeCode.events(), Event::ALL);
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
        assert_eq!(Harness::Kimi.events(), with_subagents);
        assert_eq!(Harness::OpenCode.events(), core);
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
            assert!(
                h.left_to_do()
                    .unwrap()
                    .contains(&format!("`nomd mcp --harness {}`", h.name()))
            );
        }
        assert!(Harness::ClaudeCode.claude_transcript());
        assert_eq!(Harness::ClaudeCode.left_to_do(), None);
    }
}

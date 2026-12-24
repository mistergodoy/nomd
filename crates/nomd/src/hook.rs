//! Claude Code hooks: `nomd hook <event>`, with the event's JSON on stdin.
//!
//! Other harnesses copied the format (Codex, Kimi Code, ZCode), and run
//! the same hooks as `nomd hook --harness <h> <event>` (#647, #648): what
//! differs from one to another (the shell tools, the field of the call's
//! id, the messages a harness writes itself, the transcript's format) comes
//! from `harness.rs`, never from the fields of the input. The input is read
//! the same for all: the message (`prompt`) as a string, or as a list of
//! parts whose text ones are joined (Kimi Code, [`prompt_text`]).
//!
//! - `session-start`: opens (or resumes) the session under Claude Code's
//!   `session_id` and injects the start context; after a compaction the
//!   deduplication starts over (a new context epoch). The compaction is
//!   marked next to every database the hook may work in before any is
//!   opened ([`candidates`]) and next to every one the session worked in,
//!   found from where it is now or not (`session_dbs`: a nested
//!   repository it left, where its MCP server stays). Whichever process
//!   of the session opens a database first takes the mark there and
//!   advances the epoch, once: this hook, or the next one, the MCP server
//!   or the nomd the agent runs if this one fails before (#449,
//!   [`mark_compaction`], [`take_compactions`]). A resume of a session
//!   whose conversation still has its start (the guide in its current
//!   epoch) gets only what is new (`Store::context_resume`). While it runs,
//!   the session's folder of nomd's own holds its mark
//!   (`session_dbs::start_begins`, #700), for the first message to wait
//!   for, until its output is written ([`finished`]). Before it builds its
//!   context it decides, against that message, whether it gives it
//!   (`session_dbs::StartMark::decide`): one the message waited for no
//!   more builds and gives nothing, its notes included ([`LATE_START`]),
//!   which Claude Code would hold back to the next turn, and `todo` brings
//!   it then. Whatever it decides, it ends only a turn opened before it
//!   began, never that message's (`Store::close_turn_before`, #716). One
//!   that gives records its context and its notes as given in one
//!   transaction, or nothing: never a guide recorded and not written. Nor
//!   does it record anything, or give it, if it finds there that a message
//!   it was not waited for by (no mark, or not made yet) already said the
//!   start did not come ([`TOLD_START`], #707): the message tells it in a
//!   transaction too, so of the two only the first counts. A resume that
//!   began after the notice is not what it is about, and gives its start
//!   (`Store::missed_start_since`). The daily
//!   backup and the slow checks of `nomd verify` are not waited for: they
//!   run after it in the background, and the next start gives what they
//!   left (#706, `upkeep.rs`). The start is to take under the 5 s Claude
//!   Code's desktop app waits for it; a test counts the git processes it
//!   runs, most of its time.
//! - `prompt` (UserPromptSubmit): injects what the message points at. A
//!   broken database blocks the message (exit 2) instead of letting the
//!   agent work without its memory; input the hook cannot read does not
//!   (#334). A message Claude Code writes itself
//!   (a subagent's report, a background task's notification: see
//!   [`automatic`]) gets nothing and does not become the session's last
//!   request (#147); another harness's are not known
//!   ([`Harness::automatic`]). Codex also runs it in a subagent's thread,
//!   on what the agent that started it wrote, with the subagent's
//!   `agent_id`: the context goes to that subagent's conversation, and the
//!   message is not the session's last request (#649). The starts of the
//!   session still running are waited for ([`wait_for_start`], #700):
//!   Claude Code's desktop app sends the first message on after about 5 s,
//!   with the start still running, and a start that ends after this hook
//!   comes a turn late. At most [`START_WAIT`] for each to decide whether
//!   it gives its context, then [`START_TAIL`] for those that do; one that
//!   has not decided by then is waited for no more and gives nothing. When
//!   the start never reached the conversation (the SessionStart hook
//!   failed, timed out or was waited for no more), it says so once and
//!   sends the agent to `todo` ([`missed_start`], #257). Once it was
//!   written out ([`finished`]): a hook that ended before leaves it for the
//!   next message to say (#707). The relevance
//!   judge answers within the hook's limit, whatever came before it
//!   (`relevance::deadline`), its time counted when it is asked; with too
//!   little left then, the message goes without it, said on stderr
//!   (`Context::judge_declined`). When it fails, the mechanical selection goes,
//!   and the conversation is told once, after the context, with the reason
//!   ([`judge_failed`], #291); every failure also goes to stderr and marks
//!   the entries it let through (`judge_failed` in `injections.signals`).
//! - `stop`: if the session wrote to the database or committed (HEAD
//!   moved) after its last handoff, asks the agent for `record_session`
//!   before stopping. What a subagent still running wrote waits for its
//!   end (#703). Claude Code has no hook before `/clear` in which the
//!   agent can still act (its SessionEnd cannot block, and the model never
//!   sees its output), so the handoff must already be current when a turn
//!   ends; the `/nomd:handoff` skill the MCP server serves (`skill.rs`)
//!   asks for one by hand. When the turn left items waiting on the owner (#554), it
//!   also shows them to the owner, without blocking: a `systemMessage`
//!   with each question and its alternatives ([`owner_notice`]).
//! - `pre-compact` (PreCompact, manual or automatic): prints instructions
//!   for the compaction summary, which Claude Code takes from stdout: the
//!   items the conversation has, with their current state, named instead
//!   of rebuilt from a delivery and the changes after it (#128, #129).
//!   Nothing for a session without such items.
//! - `pre-tool-use` (PreToolUse) on shell commands, which `init --hooks`
//!   always installs (#688; in the other harnesses, only once a rule has a
//!   command trigger): the rules the command about to run
//!   triggers, as context, once per conversation (#202, [`command_rules`]).
//!   For every tool of the harness's that runs one
//!   ([`Harness::shell_tools`]): in Claude Code, Bash, PowerShell (the main
//!   shell on Windows, #264) and Monitor; the command read as the shell
//!   that runs it writes it ([`Harness::command_shell`]: Codex's Bash is
//!   PowerShell on Windows). It runs before every shell command, so it
//!   finds the database from the `.git` entries and starts git only when
//!   they lead to none, or when git's environment sets the repository
//!   ([`locate`]). It also records whose
//!   conversation each run of nomd in the command is (`shell_calls`, with
//!   the subagent's `agent_id` when one makes the call): the nomd it starts
//!   has the session in its environment, not the subagent, and takes it
//!   from that record (#525, `nomd_core::shell_calls`).
//! - `pre-tool-use` (PreToolUse) on nomd's MCP tools: records which
//!   conversation makes the call (`tool_calls`, by Claude Code's
//!   `tool_use_id`, or the field the harness puts it in,
//!   [`Harness::call_id`]): its session, its subagent when one makes it,
//!   and the folder it is made from. The MCP server reads the call's id in its
//!   `_meta` and works in that conversation, on the branch of that folder's
//!   worktree, not of the one the server started in (#454). Its process
//!   outlives a `/clear`, after which Claude
//!   Code goes on in another session (#254); a subagent shares the session
//!   and the MCP server with the agent that started it, not what it was
//!   given or what it wrote (#146). It finds the database as the one on
//!   shell commands does.
//! - `subagent-start` (SubagentStart): a subagent's conversation starts
//!   without the session's context; it gets a short guide to nomd as a
//!   subagent ([`SUBAGENT_GUIDE`], #150), recorded in its conversation.
//! - `subagent-stop` (SubagentStop): releases the claims the subagent
//!   still holds (`session-N/<agent_id>`, #150) and deletes the record of
//!   its tool calls and of its shell commands that run nomd, as the end of
//!   the session does for the session's.
//! - `session-end`: closes the session (time, commit) and releases its
//!   claims. Without a handoff, its draft becomes one, and a model is
//!   started in the background to rewrite it from the transcript
//!   (`summary.rs`), when it is Claude Code's
//!   ([`Harness::claude_transcript`]): another harness's is not noted.
//!
//! Every hook that opens the database, `pre-tool-use` included, first
//! takes the compactions of its session that wait next to it
//! ([`take_compactions`]), and so do the MCP server at each call and the
//! nomd the agent runs: nothing they read or deliver goes by a context
//! window the conversation lost. Marks that cannot be read or taken fail
//! the hook (the message's blocks) and the call, instead of letting it go
//! by the old window. Each also notes the database as one its session
//! works in, outside any database (`session_dbs`), for the start after a
//! later compaction to mark it wherever the session is then.
//!
//! The session's own events (`session-start`, `prompt`, `stop`,
//! `pre-compact`, `session-end`) also update its draft (last message,
//! changed files, HEAD, transcript): what is left if it never records a
//! handoff. `pre-tool-use` and the subagent's two do not.
//! The message hook opens a turn and the Stop hook that lets it end closes
//! it (so do the start and the end of the session's process): HEAD and
//! files that moved with no turn open are someone else's, whichever hook
//! sees them first (`draft.rs`, #222, #262, #263).
//!
//! Each event comes with the session's current folder (`cwd`), which
//! follows its `cd` and EnterWorktree: the database and git are found
//! from it. In another worktree of the repository that is the same
//! database, and HEAD is that worktree's: the handoff names the HEAD of
//! the worktree the hooks last read it in, wherever it is recorded from
//! (`draft.rs`, #261). In a repository nested in the project (a
//! submodule, a clone in vendor/), the session keeps the database that
//! knows it, found above, and git is read in that database's worktree
//! ([`locate`]); the nomd its agent runs finds them the same way (#455).
//! A database on the way that cannot be read, or stays busy past its
//! timeout, may be the session's: the hook (the message's blocks) and
//! the command fail, naming it, instead of working in another one or
//! saying there is none. So does a folder on the way that cannot be read,
//! where nothing can tell whether the session's database is there, when
//! it comes before the database that knows the session in the order the
//! places take precedence (`location::places`), the same with git and
//! without it. A hook waits for the locks on its database [`DB_WAIT`] in
//! all (#476): finding it and opening it, another connection's migration
//! included, by the clock from its start; then its statements, its
//! writes, what that left, all together. The message's hook still has the
//! relevance judge to wait for within Claude Code's limit.
//!
//! Context goes out as `hookSpecificOutput.additionalContext`, which
//! Claude Code passes on whole up to 10,000 characters: the start, the
//! longest, stays under `START_CHARS` with its `nomd verify` notes (#244),
//! measured as the harness measures ([`Harness::hook_limit`]: Codex counts
//! bytes of UTF-8, #649). A hook waits for its database [`DB_WAIT`] in
//! all, or what the harness leaves it ([`Harness::db_wait`]: Codex kills
//! its SessionEnd at 3 s, so there no wait goes past that deadline, to the
//! hook's end).
//! Nor does a git that never ends hold a hook to the harness's limit
//! (#629, `git::end_by`): its git calls end when the relevance judge must
//! have answered (Codex's SessionEnd: when its waits for the database do),
//! and it goes on without what they did not say, which it leaves for the
//! session's next hook to record ([`GIT_CUT_SHORT`]); without the branch,
//! it gives only [`git_failed`].
//! Other failures exit 1: Claude Code shows them and carries on. A command
//! line clap refuses, such as an event this nomd does not know (hooks a
//! newer one installed), fails as its event does, not with clap's 2, which
//! would block in Stop and PreToolUse too ([`refused`], #289); a harness
//! this nomd does not know (`--harness`, hooks a newer one installed) fails
//! without blocking, whatever the event, as an event it does not know
//! does, which is what a nomd from before `--harness` takes the harness
//! for. Input the hook cannot read ([`BadInput`]: not JSON, no
//! `session_id`) exits 1 in the message's hook too: it comes the same when
//! the message is sent again (#334). Before that, little is refused: a
//! field in a shape nomd does not expect is absent ([`lenient`]), and half
//! an emoji's UTF-16 pair, escaped alone, is U+FFFD ([`mend_surrogates`]).
//!
//! `init --hooks` writes each hook in exec form ([`install`], #519):
//! `"command": "nomd"` with `"args": ["hook", "<event>"]`, which Claude
//! Code starts directly. In shell form (`"command": "nomd hook <event>"`,
//! what it wrote before) the command goes through a shell first: Git Bash
//! on Windows, about 50 ms more per hook, and the PreToolUse hook runs
//! before every shell command. A Claude Code older than 2.1.139, which
//! does not know `args`, would run `nomd` alone through the shell: that
//! is the hook its input names ([`bare`]), not clap's 2.
//!
//! Everything a hook sends the agent is recorded in `injections` first,
//! so the session page shows exactly what reached it (#103): the context
//! records itself as it is built, and what the hook adds (the `nomd
//! verify` notes, the Stop request) goes through `Store::record_text`.
//! A test checks that what each hook sent equals what it recorded. Three
//! warnings go unrecorded, since there is no database open to record them in:
//! that there is none ([`NO_DATABASE`]), that a newer nomd migrated it
//! ([`OUTDATED`], #200), and that git did not answer, so that nomd cannot
//! tell the branch ([`git_failed`], #341).
//!
//! Each hook run but `pre-tool-use` also goes into the session's log
//! (`calls`, #499, `nomd_core::session_log`): the event (the start with
//! its source), the message for `prompt`, the subagent's type for
//! `subagent-start` and `subagent-stop`, and the commits HEAD moved by
//! since the session's previous hook (`git::head_moves`), with the time
//! and the last event of when it started.

use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, anyhow, bail};
use clap::ValueEnum;
use nomd_core::context::{
    COMMAND_BUDGET, DEFAULT_COUNTER, PROMPT_BUDGET, Piece, START_BUDGET, START_CHARS, utf16_len,
};
use nomd_core::draft::Activity;
use nomd_core::session_log::{COMMITS_MAX, CallVia, JudgeRun, NewCall};
use nomd_core::verify::Finding;
use nomd_core::{Actor, Store, db, git, location};
use serde::Deserialize;
use serde_json::json;

use crate::harness::{CallId, Harness};
use crate::session_dbs::{Decided, StartMark};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Event {
    SessionStart,
    Prompt,
    Stop,
    PreCompact,
    PreToolUse,
    SubagentStart,
    SubagentStop,
    SessionEnd,
    /// After a compaction, where SessionStart does not run then (Kimi Code,
    /// #650): it opens the new context window. No event of Claude Code's
    /// install.
    PostCompact,
}

impl Event {
    /// As the hook settings name it: Claude Code's, which Codex copied.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Event::SessionStart => "SessionStart",
            Event::Prompt => "UserPromptSubmit",
            Event::Stop => "Stop",
            Event::PreCompact => "PreCompact",
            Event::PreToolUse => "PreToolUse",
            Event::SubagentStart => "SubagentStart",
            Event::SubagentStop => "SubagentStop",
            Event::SessionEnd => "SessionEnd",
            Event::PostCompact => "PostCompact",
        }
    }

    /// Subcommand, as written in the hook settings.
    pub fn arg(self) -> &'static str {
        match self {
            Event::SessionStart => "session-start",
            Event::Prompt => "prompt",
            Event::Stop => "stop",
            Event::PreCompact => "pre-compact",
            Event::PreToolUse => "pre-tool-use",
            Event::SubagentStart => "subagent-start",
            Event::SubagentStop => "subagent-stop",
            Event::SessionEnd => "session-end",
            Event::PostCompact => "post-compact",
        }
    }

    /// The tools Claude Code runs the hook for, one settings group each
    /// (the `matcher`); `[None]`: the event has no matcher. PreToolUse
    /// also runs before every shell command, whatever the rules (#688: the
    /// nomd a subagent runs there is told apart only by it, #525), one
    /// group per tool that runs one ([`Harness::shell_tools`]): an install
    /// from before #264, with only `Bash`, gets the others. Codex's are
    /// what its hooks run for, read as it reads a matcher
    /// (`codex::install_hooks`).
    pub(crate) fn matchers(self) -> Vec<Option<&'static str>> {
        match self {
            Event::PreToolUse => std::iter::once(NOMD_TOOLS)
                .chain(Harness::ClaudeCode.shell_tools().iter().copied())
                .map(Some)
                .collect(),
            _ => vec![None],
        }
    }

    /// Claude Code's, which `init --hooks` installs.
    pub const ALL: [Event; 8] = [
        Event::SessionStart,
        Event::Prompt,
        Event::Stop,
        Event::PreCompact,
        Event::PreToolUse,
        Event::SubagentStart,
        Event::SubagentStop,
        Event::SessionEnd,
    ];
}

/// The PreToolUse matcher: the tools of the MCP server registered as
/// `nomd` (what `init` registers), for Claude Code and Codex.
pub(crate) const NOMD_TOOLS: &str = "mcp__nomd__.*";

/// The time limit `init --hooks` gives each hook. Claude Code kills a hook
/// that passes it and takes nothing from it: what a hook waits for (the
/// relevance judge, `relevance.rs`) stays well under it (#265).
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// How long a hook waits for the locks other connections hold on its
/// database, in all (#476). By the clock from its start: asking the
/// databases on the way up for its session ([`locate`]), a development
/// build's look at the version of its own (`guard_migration`) and opening
/// it, another connection's migration included, which a command or the
/// MCP server waits for as long as its version moves (`db::open_until`),
/// with the backup before it and the read of the base branch. Then what
/// that left, for the waits of all its statements together, its writes
/// (`Store::open_until`): what it does between them, git or the relevance
/// judge, takes nothing from it. Before, each of those statements waited
/// up to 5 s. Past it the hook fails with "database is locked", saying
/// why, instead of being killed at [`TIMEOUT`] with nothing said; the
/// message's relevance judge has what the rest leaves (`relevance.rs`).
pub const DB_WAIT: Duration = Duration::from_secs(5);

/// The fields nomd reads; Claude Code sends more. Each one is read on its
/// own ([`lenient`]): a field in a shape nomd does not expect is absent.
#[derive(Debug, Default, Deserialize)]
struct Input {
    /// The event, as Claude Code names it (`UserPromptSubmit`): what
    /// [`bare`] runs.
    #[serde(default, deserialize_with = "lenient")]
    hook_event_name: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    session_id: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    cwd: Option<PathBuf>,
    /// SessionStart: startup, resume, clear, compact, fork.
    #[serde(default, deserialize_with = "lenient")]
    source: Option<String>,
    /// UserPromptSubmit: a string, or a list of parts ([`prompt_text`]).
    #[serde(default, deserialize_with = "prompt_text")]
    prompt: Option<String>,
    /// Stop: already continuing because of a stop hook.
    #[serde(default, deserialize_with = "lenient")]
    stop_hook_active: bool,
    /// Claude Code's transcript (JSON lines).
    #[serde(default, deserialize_with = "lenient")]
    transcript_path: Option<String>,
    /// PreToolUse: the call's id, which the MCP server gets in `_meta`.
    #[serde(default, deserialize_with = "lenient")]
    tool_use_id: Option<String>,
    /// PreToolUse: the call's id where Kimi Code puts it
    /// ([`Harness::call_id`]).
    #[serde(default, deserialize_with = "lenient")]
    tool_call_id: Option<String>,
    /// PreToolUse: the tool called (`Bash`, `PowerShell`, `mcp__nomd__show`).
    #[serde(default, deserialize_with = "lenient")]
    tool_name: Option<String>,
    /// PreToolUse: the call's arguments; for a shell tool, its `command`.
    #[serde(default, deserialize_with = "lenient")]
    tool_input: Option<serde_json::Value>,
    /// Set when a subagent made the call (PreToolUse and other events).
    #[serde(default, deserialize_with = "lenient")]
    agent_id: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    agent_type: Option<String>,
}

/// A field of the input in a shape nomd does not expect reads as absent
/// (its default), not as input the hook cannot read (#334):
/// `"stop_hook_active": null`, or a type a newer Claude Code changed. One
/// such field would otherwise fail the whole hook, and bar the message.
fn lenient<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The message of UserPromptSubmit: a string (Claude Code, Codex), or a
/// list of parts (Kimi Code: `[{"type": "text", "text": "..."}]`, with an
/// image as a part of its own), whose text parts are the message, one
/// line apart. A list with no text part, or another shape, reads as absent
/// ([`lenient`]).
fn prompt_text<'de, D>(d: D) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => Some(s),
        serde_json::Value::Array(parts) => {
            let texts: Vec<&str> = parts
                .iter()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n"))
        }
        _ => None,
    })
}

impl Input {
    /// The PreToolUse call's id, from the field `harness` puts it in.
    fn call_id(&self, harness: Harness) -> Option<&str> {
        match harness.call_id() {
            CallId::ToolUseId => self.tool_use_id.as_deref(),
            CallId::ToolCallId => self.tool_call_id.as_deref(),
        }
    }
}

/// Claude Code's input on stdin, which is the same each time the event
/// comes again ([`BadInput`]). Bytes that are not UTF-8 become U+FFFD.
fn read_input() -> Result<Input> {
    let mut raw = Vec::new();
    std::io::stdin().read_to_end(&mut raw).context(BadInput)?;
    let raw = String::from_utf8(raw)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    parse_input(&raw)
}

/// The event's JSON (empty: no field). An escaped UTF-16 surrogate that is
/// not half of a pair is read as U+FFFD ([`mend_surrogates`]). Kimi Code
/// gives the main conversation the `agent_id` "main": no subagent's (#745).
fn parse_input(raw: &str) -> Result<Input> {
    if raw.trim().is_empty() {
        return Ok(Input::default());
    }
    let mut input: Input = serde_json::from_str(&mend_surrogates(raw)).context(BadInput)?;
    input.agent_id = input.agent_id.filter(|a| a != "main");
    Ok(input)
}

/// `raw` (JSON) with every escaped UTF-16 surrogate that is not half of a
/// pair written as the escape of U+FFFD: serde_json refuses the whole input
/// with one (#334). A text cut in the middle of an emoji by whoever
/// truncated it in UTF-16 keeps half of the pair, which `JSON.stringify`
/// writes as `\ud83d`, alone. Unchanged (borrowed) when there is none.
fn mend_surrogates(raw: &str) -> std::borrow::Cow<'_, str> {
    /// The UTF-16 unit of the four hex digits at `at`.
    fn unit(b: &[u8], at: usize) -> Option<u16> {
        let digits = b.get(at..at + 4)?;
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    }
    let b = raw.as_bytes();
    let mut mended = String::new();
    // Up to where `raw` is already in `mended`; 0: nothing mended.
    let mut kept = 0;
    let mut i = 0;
    // A backslash only begins an escape: outside a string it is not JSON.
    // `i` passes the end after a backslash that ends the input.
    while let Some(at) = b
        .get(i..)
        .and_then(|rest| rest.iter().position(|&c| c == b'\\'))
        .map(|p| p + i)
    {
        // Past the escape's two characters (`\\` is one escape, whose
        // second backslash begins none); the hex digits hold none.
        i = at + 2;
        let lone = match (b.get(at + 1) == Some(&b'u'))
            .then(|| unit(b, at + 2))
            .flatten()
        {
            Some(0xD800..=0xDBFF) => {
                let paired = b.get(at + 6..at + 8) == Some(b"\\u".as_slice())
                    && matches!(unit(b, at + 8), Some(0xDC00..=0xDFFF));
                if paired {
                    i = at + 12;
                }
                !paired
            }
            Some(0xDC00..=0xDFFF) => true,
            _ => false,
        };
        if lone {
            mended.push_str(&raw[kept..at]);
            mended.push_str("\\ufffd");
            kept = at + 6;
            i = kept;
        }
    }
    if kept == 0 {
        return std::borrow::Cow::Borrowed(raw);
    }
    mended.push_str(&raw[kept..]);
    std::borrow::Cow::Owned(mended)
}

/// Claude Code's input that the hook cannot read (#334): not JSON, not the
/// event's object, no `session_id`. It comes the same again when the event
/// does (the message sent again, the next stop): no one can fix it on the
/// spot, so it fails without blocking (#200), even the message's.
#[derive(Debug)]
struct BadInput;

impl std::fmt::Display for BadInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("reading the hook input")
    }
}

pub fn run(event: Event, harness: Harness, db: Option<PathBuf>) -> ExitCode {
    let mut pending = Pending::default();
    let mut result = read_input().and_then(|input| handle(event, harness, db, input, &mut pending));
    // Hooks of the user's, not of a project's (Kimi Code, #650): a project
    // with no database is one without nomd, which they have nothing to say
    // of.
    if harness.hooks_every_project()
        && result
            .as_ref()
            .is_err_and(|e| e.downcast_ref::<NoDatabase>().is_some())
    {
        result = Ok(None);
    }
    let code = respond(event, result);
    finished(pending);
    code
}

/// What a hook leaves to do once its output is written ([`finished`]).
#[derive(Default)]
struct Pending {
    /// A SessionStart hook's mark that it runs (#700,
    /// `session_dbs::StartMark`).
    start: Option<crate::session_dbs::StartMark>,
    /// The store of a message hook that says the start did not come
    /// ([`missed_start`]), to record that it was written (#707).
    told: Option<Store>,
}

/// The end of a hook, its output written ([`respond`], which panics if it
/// cannot) and flushed here. A start's mark goes only now (#700), so that
/// a message that saw it go finds the start's output out, as its records
/// say; before the mark goes, a test may hold it here ([`gate`]). The
/// notice that the start did not come counts as told only now (#707): a
/// hook that ends before leaves it for the next message, and so does one
/// that cannot record it, at worst told twice.
fn finished(pending: Pending) {
    use std::io::Write as _;
    let Pending { start, told } = pending;
    if start.is_none() && told.is_none() {
        return;
    }
    let flushed = std::io::stdout().flush();
    if let Some(mut store) = told
        && flushed.is_ok()
        && let Err(e) = store.missed_start_written()
    {
        eprintln!("nomd: recording that the message said its start did not come: {e}");
    }
    if start.is_some() {
        gate("start-ends", true);
    }
    drop(start);
}

/// What a hook's run comes to: its output, and its exit code. The output
/// goes with `println!`, not `outln!` ([`crate::output`]): Claude Code reads
/// it to the end, and a write that fails is a hook that failed.
#[allow(clippy::print_stdout, reason = "the hook's stdout is Claude Code's")]
fn respond(event: Event, result: Result<Option<String>>) -> ExitCode {
    match result {
        Ok(Some(out)) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        // A newer nomd migrated the database (#165): this one cannot read
        // it, and blocking would stop the conversation until someone
        // reinstalls. The message goes through, with a warning.
        Err(e) if schema_too_new(&e) => warn(event, &e, OUTDATED),
        // Hooks without a database: a fresh clone of a project whose
        // versioned settings install them (#194). Blocking every message
        // until someone runs init would be worse than a warning.
        Err(e) if e.downcast_ref::<NoDatabase>().is_some() => warn(event, &e, NO_DATABASE),
        // Git not in the PATH the hook runs with, or that refuses the
        // repository (#341): the same at each message, until someone fixes
        // the machine.
        Err(e) if e.downcast_ref::<git::Failed>().is_some() => warn(event, &e, &git_failed(&e)),
        // Input the hook cannot read (#334) comes the same again: blocking
        // would bar the message each time it is sent.
        Err(e) if e.downcast_ref::<BadInput>().is_some() => {
            eprintln!("nomd: {e:#}");
            failure(None)
        }
        Err(e) => {
            eprintln!("nomd: {e:#}");
            failure(Some(event))
        }
    }
}

/// The exit code of a hook that failed. Only UserPromptSubmit blocks (2):
/// better than letting the agent work without its memory, and the user
/// sees why. The others exit 1, which Claude Code shows and carries on, and
/// so does a failure of no event's (`None`), which blocks nothing.
fn failure(event: Option<Event>) -> ExitCode {
    ExitCode::from(if event == Some(Event::Prompt) { 2 } else { 1 })
}

/// Whether a command line is `nomd hook ...`, and its event as written
/// (`Some(None)`: none). Only for a command line clap refused (#289), which
/// therefore cannot be read with clap: the words that are not options,
/// `--db` (the one global option with a value) and `--harness` taking the
/// next word, unless that word is a `--harness` ([`words`]).
pub fn invoked(args: impl IntoIterator<Item = OsString>) -> Option<Option<String>> {
    let (words, _) = words(args);
    let mut words = words.into_iter();
    (words.next()? == "hook").then(|| words.next())
}

/// How a `nomd hook` command line names its harness ([`invoked_harness`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedHarness {
    /// The word after `--harness` (or `--harness=`); `None` when it has
    /// none.
    pub name: Option<String>,
    /// Whether it comes after the event (`hook <event> --harness <h>`),
    /// which is refused ([`misplaced_harness`]).
    pub after_event: bool,
}

/// The harness a `nomd hook` command line names (`--harness <h>` or
/// `--harness=<h>`; the last, if more than one), as [`invoked`] reads it,
/// so with or without clap: `None` when it names none.
pub fn invoked_harness(args: impl IntoIterator<Item = OsString>) -> Option<NamedHarness> {
    words(args).1
}

/// The words of a command line that are not options, and the harness it
/// names ([`invoked_harness`]). The first word is the command (`hook`) and
/// the second its event: a `--harness` once two are read comes after it.
/// A `--harness` (or `--harness=<h>`) is one wherever it comes, never the
/// value of the option before it (#648, review of 9fab4ef): in `nomd hook
/// prompt --db --harness=codex`, which clap refuses for the `--db` with no
/// value, the harness is codex, after the event, not the `--db`'s file.
fn words(args: impl IntoIterator<Item = OsString>) -> (Vec<String>, Option<NamedHarness>) {
    /// The word after an option, as its value: none if it is a `--harness`.
    fn value(args: &mut std::iter::Peekable<impl Iterator<Item = OsString>>) -> Option<OsString> {
        args.next_if(|w| w != "--harness" && !w.to_string_lossy().starts_with("--harness="))
    }
    let mut words = Vec::new();
    let mut harness = None;
    let mut args = args.into_iter().skip(1).peekable();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        let name = if arg == "--harness" {
            Some(value(&mut args).map(|w| w.to_string_lossy().into_owned()))
        } else {
            text.strip_prefix("--harness=").map(|h| Some(h.to_owned()))
        };
        if let Some(name) = name {
            harness = Some(NamedHarness {
                name,
                after_event: words.len() >= 2,
            });
        } else if arg == "--db" {
            value(&mut args);
        } else if !text.starts_with('-') {
            words.push(text.into_owned());
        }
    }
    (words, harness)
}

/// `nomd hook <event> --harness <h>`, the harness after the event (#648),
/// refused whatever the event, without blocking: clap takes it, but a nomd
/// from before `--harness` reads it as that event's hook with an option it
/// does not take, which fails as the event fails ([`refused`], #289), and
/// the message's blocks (2). So a hook written so fails from the first run
/// of this nomd too, before an older one can bar a message with it, and
/// gets written as `hook --harness <h> <event>` ([`Harness::hook_args`]),
/// which an older nomd reads as an event it does not know.
pub fn misplaced_harness() -> ExitCode {
    eprintln!(
        "nomd: write --harness before the event, as `nomd hook --harness <harness> <event>`: a \
         nomd from before --harness reads `nomd hook <event> --harness <harness>` as that \
         event's hook, and on the message's it fails blocking the message"
    );
    failure(None)
}

/// `nomd hook` with a command line clap refused: an event this nomd does
/// not know (hooks installed by a newer one, #165), an empty `--db`, an
/// option it does not take. Clap's message on stderr and the exit code of
/// the event's other failures ([`failure`]), not clap's 2: an unknown
/// event is never the message's, which every nomd knows. A harness this
/// nomd does not know (`harness`, as [`invoked_harness`] reads it), or a
/// `--harness` with none, fails without blocking whatever the event (#648):
/// hooks a newer nomd installed for a harness this one cannot serve, which
/// must not bar the message or the stop. So does a harness after the
/// event ([`misplaced_harness`]), and any line clap refused that names a
/// harness, one this nomd knows before the event included (review of
/// 9fab4ef): the hooks of the other harnesses are written whole by `init`
/// ([`Harness::hook_args`]), so a line of theirs clap refuses is one this
/// nomd did not write, nor can read for sure, which must not bar the
/// message either. A line clap takes is no refused line, with a harness
/// or not: `nomd hook --harness codex prompt --db <missing>` runs the
/// hook, which fails as Claude Code's does ([`respond`], review of
/// 83e0bb5): a `--db` (or `NOMD_DB`) that does not exist is an error
/// someone fixes on the spot, and the message's hook blocks on it, as on
/// a broken database (decision #200).
pub fn refused(e: &clap::Error, event: Option<&str>, harness: Option<&NamedHarness>) -> ExitCode {
    let _ = e.print();
    if let Some(named) = harness {
        match named.name.as_deref() {
            Some(word) if Harness::from_str(word, false).is_err() => {
                eprintln!(
                    "nomd: nomd {} has no harness `{word}`; if a newer nomd installed these \
                     hooks, install that version",
                    env!("CARGO_PKG_VERSION")
                );
                return failure(None);
            }
            Some(_) if named.after_event => return misplaced_harness(),
            _ => {}
        }
    }
    let known = event.and_then(|w| Event::from_str(w, false).ok());
    if let (Some(word), None) = (event, known) {
        eprintln!(
            "nomd: nomd {} has no hook event `{word}`; if a newer nomd installed these hooks, \
             install that version",
            env!("CARGO_PKG_VERSION")
        );
    }
    failure(known.filter(|_| harness.is_none()))
}

/// `nomd` with no word at all, which clap refuses for lacking a command,
/// run as a hook: the hook `init --hooks` writes in exec form (`args`,
/// #519) as a Claude Code older than 2.1.139 would run it, `command` alone
/// through the shell, since it does not know `args`. Clap's 2 would bar
/// the message and keep the agent from stopping; instead it is the hook of
/// the event the input names (`hook_event_name`, sent since Claude Code
/// 1.0.41), as if `nomd hook <event>` had run. A hook is told by
/// `CLAUDE_PROJECT_DIR`, which Claude Code gives hooks (since 1.0.58) and
/// the agent's commands do not have, and by its input on stdin, which is
/// read only then: `nomd` typed in a terminal, or run from a script, gets
/// clap's help as before (`None`). Input that names no event of nomd's, or
/// that cannot be read ([`BadInput`]), gets clap's message and the exit
/// code of a failure that does not block (1). Claude Code's only: the other
/// harnesses' hooks are written with `hook --harness <h> <event>` whole
/// ([`Harness::hook_args`]).
pub fn bare(e: &clap::Error, db: Option<PathBuf>) -> Option<ExitCode> {
    use std::io::IsTerminal as _;
    if std::env::args_os().len() != 1
        || std::env::var_os("CLAUDE_PROJECT_DIR").is_none()
        || std::io::stdin().is_terminal()
    {
        return None;
    }
    let input = read_input();
    let event = input
        .as_ref()
        .ok()
        .and_then(|i| i.hook_event_name.as_deref())
        .and_then(|name| Event::ALL.into_iter().find(|e| e.name() == name));
    let Some(event) = event else {
        let _ = e.print();
        if let Err(e) = &input {
            eprintln!("nomd: {e:#}");
        }
        return Some(failure(None));
    };
    let mut pending = Pending::default();
    let code = respond(
        event,
        input.and_then(|i| handle(event, Harness::ClaudeCode, db, i, &mut pending)),
    );
    finished(pending);
    Some(code)
}

/// The message goes through: the error on stderr, and for the message and
/// the start, `text` for the agent (with `println!`, as [`respond`]).
#[allow(clippy::print_stdout, reason = "the hook's stdout is Claude Code's")]
fn warn(event: Event, e: &anyhow::Error, text: &str) -> ExitCode {
    eprintln!("nomd: {e:#}");
    if matches!(event, Event::Prompt | Event::SessionStart)
        && let Some(out) = context_output(event, text)
    {
        println!("{out}");
    }
    ExitCode::SUCCESS
}

/// No database where the hook looked (not given with --db/NOMD_DB).
#[derive(Debug)]
pub(crate) struct NoDatabase(PathBuf);

impl std::fmt::Display for NoDatabase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "no nomd database for {}; run `nomd init` (or remove the nomd hooks)",
            self.0.display()
        )
    }
}

impl std::error::Error for NoDatabase {}

/// What the agent reads when the hooks find no database.
const NO_DATABASE: &str = "nomd: this project has nomd hooks but no nomd database yet (a fresh clone, or one never initialized), so there is no project memory for this message. Tell the user: run `nomd init` in the repository to start it, or remove the nomd hooks.";

/// What the agent reads when git does not answer in the repository
/// (#341), with why, masked (#169).
fn git_failed(failed: &anyhow::Error) -> String {
    let why = nomd_core::secrets::mask_cut(&failed.to_string(), GIT_ERROR_CHARS);
    format!(
        "nomd: the project's memory was not loaded for this message, since nomd cannot tell \
         the branch. {why}\nTell the user."
    )
}

/// What a hook says when a git call did not end in the time it has
/// ([`git::end_by`], #629) but it could tell the branch: the start to the
/// agent, the others on stderr.
const GIT_CUT_SHORT: &str = "git did not end in the time this hook has for it, so the changed \
files and the commits were not read. `git status` is probably stuck in this worktree (a \
core.fsmonitor hook, a network drive): tell the user";

/// The most characters of git's error in [`git_failed`].
const GIT_ERROR_CHARS: usize = 1000;

/// What the agent reads when the database is newer than the hook's nomd.
const OUTDATED: &str = "nomd: the project database was migrated by a newer nomd than the one \
the hooks run, so the project's memory was not loaded for this message. Tell the user: \
install the newer nomd (the same version that migrated the database) and restart the MCP \
server (/mcp).";

fn schema_too_new(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        matches!(
            c.downcast_ref::<nomd_core::Error>(),
            Some(nomd_core::Error::SchemaTooNew { .. })
        )
    })
}

/// The hook of `event`. What waits for its output to be written goes in
/// `pending`, for the caller to end with ([`finished`]).
fn handle(
    event: Event,
    harness: Harness,
    db: Option<PathBuf>,
    input: Input,
    pending: &mut Pending,
) -> Result<Option<String>> {
    // No wait for the database goes past it: DB_WAIT, or less where the
    // harness gives the hook less (Codex's SessionEnd, #649), and there no
    // wait of the hook's statements either.
    let wait = harness.db_wait(event);
    let began = Instant::now();
    // The same, by the clock the session's hooks share (#700).
    let began_at = SystemTime::now();
    // Under the tests' gates, as long as a hook runs at most: hooks that
    // meet there all wait for the database, and on a loaded machine one
    // of them went past DB_WAIT (#728).
    let until = began + gates().map_or(wait.within, |_| TIMEOUT);
    // Nor a git call (#629), past when the relevance judge must have
    // answered: what the hook has by then still goes out.
    git::end_by(if gate_open("git-ends-soon") {
        began + Duration::from_secs(2)
    } else if wait.whole {
        until
    } else {
        crate::relevance::deadline(began)
    });
    let Some(session) = input.session_id.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Err(anyhow!("it has no session_id").context(BadInput));
    };
    let cwd = match &input.cwd {
        Some(c) => c.clone(),
        None => std::env::current_dir().context("reading the current directory")?,
    };
    // A start of the session running, for its first message to wait for
    // (#700): marked before anything can wait.
    if event == Event::SessionStart {
        pending.start = crate::session_dbs::start_begins(session);
    }
    // Before every shell command or nomd tool call: without git.
    if event == Event::PreToolUse {
        let shell = input
            .tool_name
            .as_deref()
            .is_some_and(|t| harness.shell_tools().contains(&t));
        return if shell {
            command_rules(&cwd, db, session, &input, harness, until)
        } else {
            record_call(&cwd, db, session, input.call_id(harness), &input, until)
        };
    }
    if matches!(event, Event::SubagentStart | Event::SubagentStop) && input.agent_id.is_none() {
        return Ok(None);
    }
    // Kimi Code runs these for a subagent too, with its id (#650): its turn
    // is not the session's, nor is its context window.
    if matches!(event, Event::Stop | Event::PostCompact)
        && harness == Harness::Kimi
        && input.agent_id.is_some()
    {
        return Ok(None);
    }
    // A compaction is marked before anything can fail or wait on a
    // database, finding the session's one included (`locate` opens each
    // database it asks about the session): next to every one this hook
    // may work in, found without SQLite or git ([`candidates`]), and every
    // one the session worked in, wherever it is now (`session_dbs`: that
    // of a nested repository it left, where its MCP server stays). If this
    // hook goes no further, the next process of the session that opens
    // the database opens the context window this one did not (#449).
    let compact = event == Event::PostCompact
        || event == Event::SessionStart && input.source.as_deref() == Some("compact");
    let compaction = compact.then(|| {
        let token = compaction_token();
        let mut marked = candidates(&cwd, db.as_deref());
        for worked in crate::session_dbs::of(session) {
            if !marked.contains(&worked) {
                marked.push(worked);
            }
        }
        for db in &marked {
            mark_compaction(db, session, &token);
        }
        (token, marked)
    });
    // A session that has just started (`startup`, or the one a /clear
    // opens) is new: no database knows it, so the nearest is its own, and
    // asking the others would only wait on, or fail by, one that is not
    // (#455).
    let new = event == Event::SessionStart
        && matches!(input.source.as_deref(), Some("startup" | "clear"));
    let asked: &[&str] = if new { &[] } else { &[session] };
    let place = locate(&cwd, db, asked, true, Some(until))?;
    // Found only with git, none of the candidates.
    if let Some((token, marked)) = &compaction
        && !marked.contains(&place.db)
    {
        mark_compaction(&place.db, session, token);
    }
    let compaction = compaction.map(|(token, _)| token);
    // From here on, `cwd` is where git is read: the event's folder, or the
    // worktree whose database knows the session (#261).
    let explicit = place.explicit;
    let (path, mut store, cwd) = open(place, session, until, wait.whole)?;
    // A subagent that is a session of its own (ZCode, #652): its guide, and
    // nothing else here (the rules before its shell commands came above,
    // `command_rules`). No session of nomd's: its tool calls work in its
    // parent's (`harness::session_from_meta`).
    if harness.child_session(session) {
        return Ok(match event {
            Event::SessionStart => context_output(event, &subagent_guide(&store)?),
            _ => None,
        });
    }
    // When the hook started, for the session's log (#499).
    let mark = store.call_mark()?;
    // Only one the summarizer can read (`summary.rs`): another harness's
    // session that ends without a handoff keeps its draft as one.
    let transcript = input
        .transcript_path
        .as_deref()
        .filter(|_| harness.claude_transcript());
    // What the hook sees goes into the session's draft. `between`: the
    // hook can run between the session's turns, so what moved since its
    // last hook with no turn open is left out (#222, #262); the Stop hook
    // ends a turn, and what moved before it is the session's. It answers
    // the commits HEAD moved by since the session's previous hook, for its
    // log (#499), and the files changed it read: the message's context
    // takes them from here instead of a second `git status` (#420).
    type Seen = (Option<String>, Vec<String>);
    let note = |store: &mut Store, prompt: Option<&str>, between: bool| -> Result<Seen> {
        // Three git processes, side by side (#706): most of the Stop hook.
        // The branch too: HEAD counts for the session's branch only while
        // it is on it (#266).
        let (files, head, amended) = std::thread::scope(|s| {
            let files = s.spawn(|| git::changed_files(&cwd));
            let amended = s.spawn(|| git::amended_from(&cwd));
            let head = git::head_and_branch(&cwd);
            let done = "reading git does not panic";
            (files.join().expect(done), head, amended.join().expect(done))
        });
        if git::cut_short() {
            eprintln!("nomd: {GIT_CUT_SHORT}");
            store.note_without_git(prompt, transcript)?;
            return Ok((None, Vec::new()));
        }
        let before = match store.actor().session_id {
            Some(id) => store.get_session(id)?.and_then(|s| s.commit_hash),
            None => None,
        };
        let moved = match (&before, &head) {
            (Some(b), Some((h, _))) if b != h => {
                Some(git::head_moves(&cwd, b, h, COMMITS_MAX).join("\n"))
            }
            _ => None,
        };
        let seen = Activity {
            prompt,
            files: &files,
            head: head.as_ref().map(|(c, _)| c.as_str()),
            branch: head.as_ref().and_then(|(_, b)| b.as_deref()),
            transcript,
        };
        if between {
            store.note_idle(&seen)?;
        }
        store.note_activity(&seen)?;
        if let Some((h, _)) = &head {
            store.note_amend(h, &amended)?;
        }
        Ok((moved, files))
    };

    // The hook's entry in the session's log (#499): its name, what it was
    // given, the commits it saw.
    let mut name = event.name().to_owned();
    let mut args: Option<String> = None;
    let mut commits: Option<String> = None;
    let mut judged: Option<JudgeRun> = None;
    // Whether it says the session's start did not come (#707).
    let mut told = false;
    let out = 'hook: {
        match event {
            Event::SessionStart => {
                store.open_session(Some(session), harness.hook_opener())?;
                if let Some(s) = input.source.as_deref() {
                    name = format!("SessionStart {s}");
                }
                store.set_context_via(Some(name.clone()));
                // This compaction's window: opened on opening the database,
                // by its mark, or before by another hook that took it; here
                // when the mark could not be made, or the session did not
                // exist yet. Once whichever (`Store::take_compaction`).
                if let Some(token) = &compaction {
                    store.take_compaction(session, token)?;
                }
                // A session or a window that is new had no message before
                // this start's process.
                let new_session =
                    matches!(input.source.as_deref(), Some("startup" | "clear" | "fork"));
                commits = note(&mut store, None, true)?.0;
                // First: it closes dead sessions, whose drafts become handoffs
                // this start then shows. What it writes is signed by no session:
                // not this one's work (#285).
                let mut notes = maintenance(&mut store, &path, &cwd);
                if git::cut_short() {
                    notes.push(GIT_CUT_SHORT.to_owned());
                }
                // The notes go after the context, in the same text, which
                // must stay under the harness's limit, in its measure
                // (#244, #649): the context gets what they leave.
                let attention = attention(&notes);
                let limit = harness.hook_limit();
                let chars = START_CHARS.saturating_sub(limit.len(&attention) + "nomd:\n".len());
                // Sessions that ended without a handoff and were never
                // summarized (dead ones, or the summary did not start).
                // Before the context: once it is recorded, only its output
                // is left to the hook (and its log).
                if let Ok(due) = store.sessions_to_summarize() {
                    crate::summary::spawn(&path, &due);
                }
                // A new process: the turn an earlier one left open ended.
                // Not one opened since this start began: its message came
                // while it ran, and its turn is that message's and the
                // Stop hook's to open and end, whatever this start decides
                // below (#700, #716). In a new session any turn is of such
                // a message, even one that ran before this hook did. A
                // compaction can come in the middle of a turn.
                if !new_session && !compact {
                    store.close_turn_before(began_at)?;
                }
                // Whether it gives its context, decided against the
                // session's message hook waiting for it (#700): the first to
                // make the start's decision decides. Late, the message hook
                // waits no more, and Claude Code would hold this start back
                // to the next turn, when what it says is old: nothing is
                // built, recorded as given or given, its notes included,
                // and `todo` brings the start as it is then.
                gate("start-decides", true);
                let decided = pending
                    .start
                    .as_ref()
                    .map_or(Decided::Give, StartMark::decide);
                // Recorded as given in one transaction (#700): the context
                // and the notes after it, or nothing, if any of it fails;
                // and nothing goes out then either. A start that recorded
                // its guide and never wrote it would keep the next message
                // from saying it did not come.
                let text = if decided == Decided::Give {
                    store.atomically(|store| {
                        // The message hook found no start running (this one
                        // had no mark, or had not made it yet) and told the
                        // conversation it did not come, sending it to `todo`
                        // (#707): late as one it waited for no more. In the
                        // same transaction as what it records, and the
                        // message hook tells it in one too: either this
                        // start records its guide first, and the message
                        // does not tell, or the message tells first, and
                        // this start records nothing as given, which `todo`
                        // then brings as it is. In a new session (startup,
                        // clear, Codex's fork) or a compaction's new window
                        // any notice was told while this start ran, however
                        // long it took to get here. A resumed one (or one
                        // that does not say what it is) may have been told
                        // by a message of an earlier run: only a notice
                        // since this start began is about it.
                        let told = if new_session || compact {
                            store.text_given(Piece::MissedStart)?
                        } else {
                            store.missed_start_since(began_at)?
                        };
                        if told {
                            return Ok(None);
                        }
                        // The session started before and its conversation
                        // still has that start (a resume): its guide in the
                        // current epoch. Not after a compaction, this one or
                        // one whose start failed, which the marks taken on
                        // opening already counted (#449). Read in the
                        // transaction that records this start: another of
                        // the session's that ran beside it may have given
                        // its own since this one opened the session (#740).
                        let again = !compact && store.guide_given()?;
                        let mut text = store
                            .context_start_within(
                                again,
                                START_BUDGET,
                                chars,
                                limit,
                                &DEFAULT_COUNTER,
                            )?
                            .text;
                        if !attention.is_empty() {
                            let mut more = String::new();
                            if text.is_empty() {
                                more.push_str("nomd:\n");
                            }
                            more.push_str(&attention);
                            store.record_text(
                                "start",
                                Piece::Verify,
                                None,
                                &more,
                                &DEFAULT_COUNTER,
                            )?;
                            text.push_str(&more);
                        }
                        Ok(Some(text))
                    })?
                } else {
                    None
                };
                let Some(text) = text else {
                    if !attention.is_empty() {
                        eprintln!(
                            "nomd: this start gave nothing, so not this either:\n{attention}"
                        );
                    }
                    args = Some(
                        match decided {
                            Decided::Late => LATE_START,
                            Decided::Failed => UNDECIDED_START,
                            Decided::Give => TOLD_START,
                        }
                        .to_owned(),
                    );
                    break 'hook Ok(None);
                };
                Ok(context_output(event, &text))
            }
            Event::Prompt => {
                store.open_session(Some(session), harness.hook_opener())?;
                store.set_context_via(Some("UserPromptSubmit".to_owned()));
                // A key the user pasted goes nowhere from here: not into the
                // database, not to the relevance judge (#169; the context
                // masks again for callers that give it raw, #389).
                let prompt =
                    nomd_core::secrets::mask(&input.prompt.unwrap_or_default()).into_owned();
                // Codex runs this hook in a subagent's thread too, on what
                // the agent that started it wrote, with the subagent's id
                // (#649): its context goes to the subagent's conversation,
                // which SubagentStart opened, and it is not the session's
                // last request. Kimi Code does too (#650), its SubagentStart
                // bringing nothing.
                let subagent = input
                    .agent_id
                    .clone()
                    .filter(|_| matches!(harness, Harness::Codex | Harness::Kimi));
                if subagent.is_some() {
                    store.set_agent(subagent.clone());
                }
                let auto = harness.automatic(&prompt);
                let request = !auto && subagent.is_none();
                // When the relevance judge must have answered, by the clock
                // from the hook's start, whatever came before it (#700).
                let judge_by = crate::relevance::deadline(began);
                // The session's starts still running are waited for (#700).
                // The wait leaves the judge its least. A subagent's
                // conversation starts with
                // SubagentStart's guide, not the session's start.
                let giving = request
                    && wait_for_start(
                        session,
                        judge_by
                            .checked_sub(crate::relevance::JUDGE_MIN)
                            .unwrap_or(began),
                    );
                // A turn starts, or goes on if the last one never reached the
                // Stop hook (#263): what moved before it, with none open, is
                // not the session's (#222).
                let (moved, changed) = note(&mut store, request.then_some(prompt.as_str()), true)?;
                commits = moved;
                args = Some(prompt.clone());
                store.set_turn_open(true)?;
                if auto {
                    break 'hook Ok(None);
                }
                // Recorded before the message's context, as it goes before
                // it.
                let mut start = String::new();
                let missed = match subagent {
                    Some(_) => {
                        if harness == Harness::Kimi && !store.guide_given()? {
                            start = subagent_guide(&store)?;
                            store.record_text(
                                "start",
                                Piece::Guide,
                                Some("UserPromptSubmit"),
                                &start,
                                &DEFAULT_COUNTER,
                            )?;
                        }
                        None
                    }
                    // A start that decided to give its context still builds
                    // it: it records it as given, and Claude Code gives it a
                    // turn late. Told now that it did not come, the
                    // conversation would find in `todo` what it records as
                    // given (#707).
                    None if giving => {
                        eprintln!(
                            "nomd: this session's start was still giving its context when the \
                             message stopped waiting for it: it comes a turn late"
                        );
                        None
                    }
                    // No start runs after a compaction (Kimi Code, #650):
                    // the message brings it, whole. Read
                    // and recorded in one transaction, as below: a start
                    // that comes after finds its guide given.
                    None if harness.message_brings_start() => {
                        start = store.atomically(|store| {
                            if store.guide_given()? {
                                return Ok(String::new());
                            }
                            let ctx = store.context_start_within(
                                false,
                                START_BUDGET,
                                START_CHARS,
                                harness.hook_limit(),
                                &DEFAULT_COUNTER,
                            )?;
                            Ok(ctx.text)
                        })?;
                        None
                    }
                    // Read and recorded in one transaction (#707): a start
                    // that records its guide between the two would count as
                    // given what the notice says did not come. A start that
                    // gets to record its context after the notice finds it
                    // there and records nothing.
                    None => store.atomically(|store| {
                        let missed = {
                            let found = (!explicit).then_some(path.as_path());
                            missed_start(store, &cwd, found, harness)?
                        };
                        if let Some(line) = missed {
                            store.tell_missed_start(line, &DEFAULT_COUNTER)?;
                        }
                        Ok(missed)
                    })?,
                };
                told = missed.is_some();
                let judge = crate::relevance::from_env_by(judge_by);
                let ctx = store.context_prompt_with(
                    &prompt,
                    &changed,
                    PROMPT_BUDGET,
                    &DEFAULT_COUNTER,
                    judge.as_deref(),
                )?;
                if !start.is_empty() && !start.ends_with('\n') {
                    start.push('\n');
                }
                let mut text = format!("{start}{}{}", missed.unwrap_or_default(), ctx.text);
                judged = Some(JudgeRun::of(&ctx, judge.is_some()));
                if let Some(why) = &ctx.judge_declined {
                    eprintln!("nomd: {why}, so it went without it and nothing was left out");
                }
                // The judge failed: the conversation is told once, and the
                // failure is recorded (#291).
                if let Some(e) = &ctx.judge_error {
                    eprintln!("nomd: the relevance judge failed, nothing was left out: {e}");
                    if !store.text_given(Piece::JudgeFailed)? {
                        let line = judge_failed(e);
                        store.record_text(
                            "prompt",
                            Piece::JudgeFailed,
                            None,
                            &line,
                            &DEFAULT_COUNTER,
                        )?;
                        text.push_str(&line);
                    }
                }
                Ok(context_output(event, &text))
            }
            Event::Stop => {
                if store.attach_session(session)?.is_none() {
                    return Ok(None);
                }
                commits = note(&mut store, None, false)?.0;
                // What the turn left waiting on the owner (#554): shown to
                // them, without holding the turn.
                let asked = owner_notice(&store.asked_since_stop()?);
                if input.stop_hook_active || !store.needs_handoff()? {
                    // The turn ends. Asking for the handoff keeps it open: the
                    // agent goes on, and the Stop hook runs again.
                    store.set_turn_open(false)?;
                    break 'hook Ok(asked.map(|m| json!({ "systemMessage": m }).to_string()));
                }
                store.record_text(
                    "stop",
                    Piece::Stop,
                    Some("Stop"),
                    STOP_REASON,
                    &DEFAULT_COUNTER,
                )?;
                let mut out = harness.keep_turn_open(STOP_REASON);
                if let Some(m) = asked {
                    out["systemMessage"] = json!(m);
                }
                Ok(Some(out.to_string()))
            }
            Event::PreCompact => {
                if store.attach_session(session)?.is_none() {
                    return Ok(None);
                }
                // Manual between turns, automatic in the middle of one.
                commits = note(&mut store, None, true)?.0;
                let Some(text) = store.compact_instructions()? else {
                    break 'hook Ok(None);
                };
                // Plain stdout: Claude Code adds it to the summary's
                // instructions.
                store.record_text(
                    "compact",
                    Piece::Compact,
                    Some("PreCompact"),
                    &text,
                    &DEFAULT_COUNTER,
                )?;
                Ok(Some(text.trim_end().to_owned()))
            }
            Event::PreToolUse => unreachable!("handled before the database is opened"),
            Event::SubagentStart => {
                if store.attach_session(session)?.is_none() {
                    return Ok(None);
                }
                store.set_agent(input.agent_id.clone());
                args.clone_from(&input.agent_type);
                // An OpenCode subagent is a session of its own there, whose
                // id is all its MCP calls and its shell have: recorded as
                // the origin of its calls, in the folder it works in (#651).
                if let Some(agent) = input
                    .agent_id
                    .as_deref()
                    .filter(|_| harness == Harness::OpenCode)
                {
                    store.record_call(
                        agent,
                        Some(agent),
                        input.agent_type.as_deref(),
                        Some(&cwd.to_string_lossy()),
                    )?;
                }
                let guide = subagent_guide(&store)?;
                store.record_text(
                    "start",
                    Piece::Guide,
                    Some("SubagentStart"),
                    &guide,
                    &DEFAULT_COUNTER,
                )?;
                Ok(context_output(event, &guide))
            }
            Event::SubagentStop => {
                if store.attach_session(session)?.is_none() {
                    return Ok(None);
                }
                if let Some(agent) = &input.agent_id {
                    store.end_agent(agent)?;
                }
                store.set_agent(input.agent_id.clone());
                args.clone_from(&input.agent_type);
                Ok(None)
            }
            Event::SessionEnd => {
                if let Some(id) = store.attach_session(session)? {
                    commits = note(&mut store, None, true)?.0;
                    store.set_turn_open(false)?;
                    // Kept as the hooks' end: an MCP server that found the
                    // session open an instant before does not reopen it
                    // (review of 650dd97, #644).
                    store.end_session_by_hook(git::head_commit(&cwd).as_deref())?;
                    if store.sessions_to_summarize()?.contains(&id) {
                        crate::summary::spawn(&path, &[id]);
                    }
                }
                Ok(None)
            }
            // Taken on opening the database, by its mark, or here when the
            // mark could not be made.
            Event::PostCompact => {
                if store.attach_session(session)?.is_none() {
                    return Ok(None);
                }
                if let Some(token) = &compaction {
                    store.take_compaction(session, token)?;
                }
                Ok(None)
            }
        }
    };
    let mut call = NewCall::new(CallVia::Hook, &name);
    call.args = args.as_deref();
    call.commits = commits.as_deref();
    call.judge = judged.as_ref();
    if let Err(e) = store.log_call(&mark, &call) {
        eprintln!("nomd: recording the hook in the session's log: {e}");
    }
    // Last (#706): they would take the processor, and the database's lock,
    // from the rest of this start.
    if matches!(event, Event::SessionStart) {
        crate::upkeep::spawn(&mut store, &path, &cwd);
    }
    if told && out.is_ok() {
        pending.told = Some(store);
    }
    out
}

/// How the messages Claude Code writes into the conversation by itself
/// begin: a subagent's report, a background task's or another session's
/// notification, a monitored pull request's event. They reach the
/// UserPromptSubmit hook like a message from the user, but nobody wrote
/// them: their text picks no context (it brought 2,600 tokens of noise
/// with one subagent's report), and they are not the user's last request.
const AUTOMATIC: [&str; 5] = [
    "<agent-message",
    "<task-notification>",
    "[SYSTEM NOTIFICATION",
    "<side-sessions-event>",
    "<ci-monitor-event>",
];

/// Whether `prompt` is a message Claude Code wrote itself ([`AUTOMATIC`]).
pub(crate) fn automatic(prompt: &str) -> bool {
    let p = prompt.trim_start();
    AUTOMATIC.iter().any(|a| p.starts_with(a))
}

/// What the message hook says when the start never reached the
/// conversation (#257), before the message's context. The `always` rules
/// come with that context; the rest of the start, from `todo`. Recorded as
/// [`Piece::MissedStart`].
const MISSED_START: &str = "nomd: the start of this session's nomd context did not reach this \
conversation (nomd's SessionStart hook failed, timed out or was still running), so it lacks \
nomd's usage guide, the project brief and the pending handoffs. Call the nomd tool todo: it \
brings what this conversation was not given (without the tool, `nomd context` prints the \
start).\n";

/// What the session's log says of a start that its message hook waited
/// for no more before it decided to give its context (#700,
/// `session_dbs::mark_late`): built for no one.
const LATE_START: &str = "late: the message hook waited for this start no more, so it was not \
built, nor its notes given (Claude Code would have given them a turn late)";

/// What the session's log says of a start that found, when it would record
/// its context, that the message hook had told the conversation it did not
/// come (#707): it found no start running to wait for. Built for no one,
/// as a late one.
const TOLD_START: &str = "late: the message hook found no start running and told the \
conversation this start did not come, so it was not built, nor its notes given";

/// What the session's log says of a start whose decision could not be
/// made (#700, `session_dbs::Decided::Failed`, said on stderr): it gives
/// nothing either.
const UNDECIDED_START: &str = "late: this start could not record its decision to give its \
context, so it was not built, nor its notes given";

/// The most a message waits for the starts of its session still running
/// to decide whether they give their context (#700, [`wait_for_start`]).
/// Claude Code already waited about 5 s for them before it sent the
/// message on.
pub(crate) const START_WAIT: Duration = Duration::from_secs(10);

/// The most a message waits more, past [`START_WAIT`], for a start that
/// decided meanwhile to give its context: it only builds it and writes it
/// then.
pub(crate) const START_TAIL: Duration = Duration::from_secs(3);

/// How often a message waiting for its session's starts looks again.
const START_POLL: Duration = Duration::from_millis(50);

/// Waits for the SessionStart hooks of Claude Code session `session` still
/// running (#700, `session_dbs::starts`): a session that opens with a
/// message in Claude Code's desktop app gets it while a start slower than
/// about 5 s still runs, and a start that ends after this hook is held back
/// to the next turn. At most [`START_WAIT`] for them to decide whether they
/// give their context; then those that have not are marked late
/// (`session_dbs::mark_late`) and give nothing, and those giving it are
/// waited for [`START_TAIL`] more. One whose decision this hook cannot
/// make (said on stderr, once) is tried again at each look until then.
/// None of it past `latest`, which leaves the relevance judge its least.
/// Where the tests hold the hooks ([`GATES_ENV`]), the message gives up
/// when they say, never by the clock (#728): on a loaded machine a start
/// can take longer than all of it.
/// Whether a start that decided to give its context still runs when the
/// wait ends: it comes a turn late, recorded as given. One still undecided
/// then, its decision never made here, is not: it may yet give its
/// context, or give nothing (its own decision failed too), and only the
/// second is likely, its folder failing both.
fn wait_for_start(session: &str, latest: Instant) -> bool {
    let from = Instant::now();
    let decide_by = (from + START_WAIT).min(latest.checked_sub(START_TAIL).unwrap_or(from));
    let mut tail_by = None;
    let mut waits = false;
    // The starts whose decision could not be made, said once each.
    let mut told: Vec<String> = Vec::new();
    loop {
        let starts = crate::session_dbs::starts(session, TIMEOUT);
        if starts.is_empty() {
            return false;
        }
        if !waits {
            gate("message-waits", false);
            waits = true;
        }
        let now = Instant::now();
        let gives_up = match gates() {
            Some(_) => gate_open("message-gives-up"),
            None => now >= decide_by,
        };
        if gives_up {
            for id in starts.running {
                if let Err(e) = crate::session_dbs::mark_late(session, &id)
                    && !told.contains(&id)
                {
                    eprintln!(
                        "nomd: could not mark a start of this session as waited for no more \
                         (tried again until the message goes on): {e}"
                    );
                    told.push(id);
                }
            }
            let by = *tail_by.get_or_insert_with(|| (now + START_TAIL).min(latest));
            if now >= by {
                return !crate::session_dbs::starts(session, TIMEOUT)
                    .giving
                    .is_empty();
            }
        }
        std::thread::sleep(START_POLL);
    }
}

/// Set to an absolute folder, where the tests meet a start and its
/// message hook at the points where they wait for each other (#700,
/// [`gate`]), instead of guessing with the clock which one gets there
/// first. Unset, as outside the tests, nothing waits there; nor in a
/// release build, whatever its environment (review of 0ec07c7): one that
/// inherited the variable would hold its start up to [`TIMEOUT`]. The
/// tests run debug builds.
const GATES_ENV: &str = "NOMD_TEST_GATES";

/// The folder of [`GATES_ENV`]; never in a release build.
fn gates() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os(GATES_ENV)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// Point `name` of a start, of its message hook (#700) or of the checks a
/// start leaves running (#706), for the tests
/// ([`GATES_ENV`]): the file `name` in that folder says it got there and,
/// with `hold`, it waits there until the file `name.go` is there too, at
/// most [`TIMEOUT`]. Nothing without the folder.
pub(crate) fn gate(name: &str, hold: bool) {
    let Some(dir) = gates() else {
        return;
    };
    let _ = std::fs::write(dir.join(name), "");
    let go = dir.join(format!("{name}.go"));
    let from = Instant::now();
    while hold && !go.exists() && from.elapsed() < TIMEOUT {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whether the tests opened gate `name` ([`gate`]): `name.go` is there.
fn gate_open(name: &str) -> bool {
    gates().is_some_and(|d| d.join(format!("{name}.go")).exists())
}

/// [`MISSED_START`] when nomd's SessionStart hook is installed for the
/// worktree, in the `harness` the hook runs in
/// ([`Harness::start_hook_installed`]), and its start did not reach this
/// conversation in its current
/// epoch (#257): it failed or timed out (it fails without blocking, #53),
/// or this hook waited for it no more ([`wait_for_start`], #700), and
/// this hook opened the session. Known by what was delivered: the
/// guide that opens every start ([`Store::guide_given`]), which `todo`
/// also brings. Once per epoch: the conversation keeps the line. `None`
/// otherwise. One recorded by a hook that ended before writing it is told
/// again (`Store::missed_start_told`, #707): the start that found it gave
/// nothing. Without the start hook nothing was meant to start the
/// conversation, and the MCP server's instructions are the guide itself.
/// A start waited for no more does not build its context ([`LATE_START`]):
/// it would come a turn late. Nor does one this hook did not find running,
/// that gets to record its context after the notice ([`TOLD_START`],
/// #707). The guide then is given only by a start that ended before this
/// hook asks, by one that began after the notice, or by `todo`.
fn missed_start(
    store: &Store,
    cwd: &Path,
    found: Option<&Path>,
    harness: Harness,
) -> nomd_core::Result<Option<&'static str>> {
    if store.guide_given()? || store.missed_start_told()? {
        return Ok(None);
    }
    // No worktree: outside git, where the hooks are in the folder of the
    // database `found` from `cwd` (#575).
    let root = store
        .actor()
        .worktree
        .as_deref()
        .map_or_else(|| location::root_outside_git(cwd, found), PathBuf::from);
    Ok(harness.start_hook_installed(&root).then_some(MISSED_START))
}

/// The most characters of the judge's error that go into
/// [`judge_failed`]'s line: a server's answer can be a whole page.
const JUDGE_ERROR_CHARS: usize = 300;

/// What the message hook says, after the message's context, the first
/// time in the conversation's epoch that the relevance judge fails (#291):
/// that nothing was filtered, why, and that every message waits for it to fail
/// until it is fixed or turned off. Without it the failure went unseen:
/// the mechanical selection looked like the judge's. Later failures go to
/// stderr and mark the entries (`judge_failed`), which `nomd stats`
/// counts. The reason is masked (#169) and kept to one line.
fn judge_failed(error: &str) -> String {
    let reason = nomd_core::secrets::mask_cut(error, JUDGE_ERROR_CHARS);
    format!(
        "nomd: the relevance judge failed on this message ({reason}), so nothing was left out: \
         what only a text match or a changed file brought went in unfiltered. Tell the user: \
         until the judge is fixed or turned off (NOMD_RELEVANCE=off), every message it should \
         read waits for it to fail and gets the unfiltered selection; `nomd stats` counts the \
         messages it failed on.\n"
    )
}

/// What a subagent's conversation starts with (#150): where the memory
/// is, and what differs for a subagent. Short: a subagent often lives for
/// one task, and the agent that started it says what the task needs.
pub const SUBAGENT_GUIDE: &str = "\
nomd: this project's memory (tasks, bugs, debts, decisions, notes, rules) lives in the nomd \
database. Use the nomd MCP tools (without them, the `nomd` CLI). You are a subagent: this \
conversation starts without the session's nomd context.
- `show` an item for its body; `search` before creating one: one already about the subject \
complemented (`update_item`; in the CLI, `nomd update ID --append`), not recorded twice.
- `start` an item (or `claim` it) before changing it: another subagent may be working on it. \
A reviewer takes work in review with `start` and `review`, then approves it (`set_status` \
done, with what it checked) or returns it (in_progress, what is missing in `reason`).
- Record what you find as items (bug, debt, decision, note), tagged with one to three of the \
project's topics (`list_topics`).
- Do not call `record_session`: the agent that started you records the session's handoff. \
Never write TODO.md, NOTES.md or similar files.";

/// [`SUBAGENT_GUIDE`], with a line for each review round open (#431):
/// what a subagent reviewing for one finds goes into the round, not into
/// the items, which only the promotion makes. Without an open round, the
/// guide alone: it weighs nothing more on every other subagent.
pub fn subagent_guide(store: &Store) -> nomd_core::Result<String> {
    let mut guide = SUBAGENT_GUIDE.to_owned();
    for r in store.open_rounds()? {
        guide.push_str(&round_line(&r));
    }
    Ok(guide)
}

/// The line of [`subagent_guide`] for round `r`.
pub fn round_line(r: &nomd_core::rounds::Round) -> String {
    format!(
        "\n- Review round {id} (for #{item}) is open: if you review for it, each finding goes to \
         `nomd round add {id}` (JSON on the standard input; `nomd round add --help`), not to \
         items: the confirmed ones become items when the round is promoted.",
        id = r.id,
        item = r.item_id
    )
}

/// What the Stop hook shows the owner when the turn left items waiting on
/// them (#554, decision #591): each with its question and alternatives,
/// and where to answer. A `systemMessage`: the owner reads it, the agent is
/// not given it, and the turn is not held. `None` without items.
fn owner_notice(asked: &[nomd_core::Item]) -> Option<String> {
    if asked.is_empty() {
        return None;
    }
    let mut out = String::from("nomd: waiting on you:");
    for i in asked {
        let choices: Vec<String> = i
            .choices
            .iter()
            .enumerate()
            .map(|(n, c)| {
                let mark = if c.wait {
                    format!(" {}", nomd_core::WAIT_MARK)
                } else {
                    String::new()
                };
                format!("{}) {}{mark}", nomd_core::Choice::letter(n), c.label)
            })
            .collect();
        out.push_str(&format!(
            "\n#{} {}: {} ({})",
            i.id,
            i.title,
            i.blocked_reason.as_deref().unwrap_or_default(),
            choices.join("; ")
        ));
    }
    out.push_str("\nAnswer in this chat, with `nomd answer`, or in `nomd web` (Waiting on you).");
    Some(out)
}

/// What the Stop hook asks the agent, when it asks (recorded as the
/// session's `stop` piece).
const STOP_REASON: &str = "nomd: this session changed the project database or committed since \
its last handoff. Call the nomd tool record_session (what was done and the next step) before \
finishing; without the tool, run `nomd handoff --summary \"...\" --next \"...\"`. Do not write \
a handoff file.";

/// The most characters ([`utf16_len`]) the start's notes take (#244): the
/// rest of the start needs the room more.
const ATTENTION_CHARS: usize = 1500;

/// The start's "needs attention" section for the `nomd verify` notes,
/// within `ATTENTION_CHARS`: the notes that fit, then how many did not.
/// Empty without notes.
pub(crate) fn attention(notes: &[String]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut out = String::from("## needs attention (nomd verify)\n");
    // Room for the closing line.
    let room = ATTENTION_CHARS - 80;
    for (n, note) in notes.iter().enumerate() {
        let line = format!("- {note}\n");
        if utf16_len(&out) + utf16_len(&line) > room {
            out.push_str(&format!(
                "- and {} more: run nomd verify\n",
                notes.len() - n
            ));
            break;
        }
        out.push_str(&line);
    }
    out
}

/// At session start: the compactions of other sessions still waiting next
/// to the database `db` (#449: a session whose hooks never reached it
/// again, which a resume would find) and the light checks of `verify
/// --fix`, after the daily backup if it is due and they repair something. Returns what the agent should know (problems left, branches to
/// ask about), with what the slow checks after the last start left: this
/// start's run once its context is out (#706, `upkeep.rs`). Never fails
/// the hook: a failure here becomes a note. The MCP server runs it too, for
/// a session it opens (#539).
pub(crate) fn maintenance(store: &mut Store, db: &Path, cwd: &Path) -> Vec<String> {
    let mut notes = Vec::new();
    if let Err(e) = take_compactions(db, store, None) {
        notes.push(format!(
            "taking the compactions of other sessions failed: {e}"
        ));
    }
    if crate::upkeep::waited()
        && let Err(e) = crate::upkeep::run(store, cwd, false)
    {
        notes.push(format!("the slow checks failed: {e}"));
    }
    match store.upkeep_notes() {
        Ok(left) => notes.extend(left),
        Err(e) => notes.push(format!("reading what the last checks left failed: {e}")),
    }
    match store.verify_start() {
        Ok(findings) => notes.extend(
            findings
                .iter()
                .filter(|f| f.needs_attention())
                .map(Finding::note),
        ),
        Err(e) => notes.push(format!("verify failed: {e}")),
    }
    notes
}

/// Where a hook of Claude Code session `session` works (#261), and a
/// command its agent runs (#455).
pub(crate) struct Place {
    /// The database.
    pub(crate) db: PathBuf,
    /// The folder git is read in: HEAD, the changed files, the branch.
    pub(crate) dir: PathBuf,
    /// Given with --db/NOMD_DB.
    pub(crate) explicit: bool,
}

/// Where a hook of Claude Code session `session`, run in `cwd`, works: the
/// database found from `cwd` (which follows the session's `cd`) if it
/// knows the session. A session that went into a repository nested in
/// its project (a submodule, a clone in vendor/) finds there the nested
/// one's database, or none (#261): it works in the nearest database above
/// that knows it, and reads git in the worktree that database was found
/// from, whose HEAD is the one its handoff names, not the nested
/// repository's. A session no database knows yet (its start) or that
/// started inside the nested repository keeps the nearest database, or
/// has none (#196). The command its agent runs (`CLAUDE_CODE_SESSION_ID`,
/// #61) finds it the same way (#455), by any of the sessions its
/// environment names (#655); one with no session (`sessions` empty: a
/// person at a terminal, or a session that has just started, which no
/// database knows) the nearest. `git`: the database is found with git
/// ([`location::find`]); otherwise from the `.git` entries, with git only
/// when nothing else finds one (the hooks before every tool call, #202),
/// or when git's environment sets the repository where the entries do not
/// say (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_COMMON_DIR`:
/// [`location::git_set_by_env`]), so that the command and every hook take
/// the same one (#455).
///
/// The places are taken in one list, nearest first, in the order
/// [`location::find`] takes them ([`location::places`]): the same with
/// git and without it, and the same for the session's database and for
/// the nearest, so that no place is asked before one that takes
/// precedence over it (#455). Each database is asked only when the answer
/// can change the choice, and once: none when it is the only one on the
/// way up (the nearest is the session's either way: the common case, a
/// session in its own project); a database shared by worktrees, found
/// from a worktree and from the main one above it, once. A database that
/// cannot be read, or stays busy past its timeout, may be the one that
/// has the session: it fails the search, naming it, instead of letting
/// the session work in another (the nested repository's, which would get
/// its writes and its compactions) or be told there is no database
/// (#455). So does a place on the way that cannot be read, where the
/// search cannot tell whether there is a database (`location`'s errors),
/// when it comes before the database chosen: the session's, or with no
/// session the nearest; one after it does not matter. The first such
/// failure ends it, so the search waits at most one timeout; a hook's
/// (`until`, [`DB_WAIT`]) waits for nothing past its deadline (#476).
pub(crate) fn locate(
    cwd: &Path,
    db: Option<PathBuf>,
    sessions: &[&str],
    git: bool,
    until: Option<Instant>,
) -> Result<Place> {
    let here = |db: PathBuf, explicit: bool| Place {
        db,
        dir: cwd.to_owned(),
        explicit,
    };
    if let Some(p) = db {
        // A folder on the way that cannot be read is its own error, not
        // "does not exist".
        if !location::is_file(&p)? {
            bail!("{} does not exist; run `nomd init`", p.display());
        }
        return Ok(here(p, true));
    }
    let info = if git {
        git::info(cwd)
    } else {
        location::git_set_by_env(cwd)
    };
    // Past the folder's own places only for a session.
    let reach = if sessions.is_empty() {
        location::Reach::Own
    } else {
        location::Reach::All
    };
    let location::Places { list, own } = location::places(cwd, info.as_ref(), reach);
    // Each database once, where it first comes; a place that cannot be
    // read, in its place. The first of the folder's own is the nearest,
    // whose git is read in `cwd`.
    let mut places: Vec<(bool, std::io::Result<location::Found>)> = Vec::new();
    for (i, found) in list.into_iter().enumerate() {
        if let Ok(f) = &found
            && places
                .iter()
                .any(|(_, p)| matches!(p, Ok(g) if same_file(&g.db, &f.db)))
        {
            continue;
        }
        places.push((i == 0 && own > 0, found));
    }
    let knows = |p: &Path, session: &str| {
        match until {
            Some(until) => db::knows_session_until(p, session, until),
            None => db::knows_session(p, session),
        }
        .with_context(|| format!("reading {} to find the session's database", p.display()))
    };
    let alone = places.len() == 1;
    let mut nearest = None;
    for (first, found) in places {
        let found = found?;
        if sessions.is_empty() {
            nearest = first.then_some(found.db);
            break;
        }
        let mut known = alone && first;
        for session in sessions {
            known = known || knows(&found.db, session)?;
        }
        if known {
            return Ok(if first {
                here(found.db, false)
            } else {
                Place {
                    db: found.db,
                    dir: found.dir,
                    explicit: false,
                }
            });
        }
        if first {
            nearest = Some(found.db);
        }
    }
    let nearest = match nearest {
        None if !git => location::find(cwd)?,
        nearest => nearest,
    };
    match nearest {
        Some(p) => Ok(here(p, false)),
        None => Err(NoDatabase(cwd.to_owned()).into()),
    }
}

/// Whether `a` and `b` are the same database file: the same path, or
/// one file once links, case and short names are resolved (git spells
/// the path its way, the `.git` entries theirs).
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(x), Ok(y)) if x == y
        )
}

/// The database at `db` by its own path, as the system resolves it
/// (`std::fs::canonicalize`): absolute (a relative path is the process's
/// folder's), with links followed, and on Windows the final path of the
/// file, by its handle. Two paths to one database, a link to it among
/// them (`--db alias.db`, which SQLite opens as the file it points to),
/// are one path here (#644). What nomd keeps beside a database goes by
/// it, the same in the hooks, the MCP server and the CLI: the MCP servers
/// that work in its sessions (`owners`), the compactions waiting
/// ([`marks_dir`], #449) and the note of the databases a session works in
/// (`session_dbs`). As given, made absolute, when it cannot be resolved (no
/// file there).
pub(crate) fn real_path(db: &Path) -> PathBuf {
    std::fs::canonicalize(db)
        .or_else(|_| std::path::absolute(db))
        .unwrap_or_else(|_| db.to_owned())
}

/// Every database a hook of a Claude Code session run in `cwd` may work
/// in, found without opening any and without git (#449), unless git's
/// environment sets the repository where the `.git` entries do not say
/// ([`location::git_set_by_env`]): the one given with --db/NOMD_DB;
/// otherwise every one on the way up, the nearest
/// first ([`location::places`]), which [`locate`] picks from by asking
/// each whether it knows the session. The SessionStart hook after a
/// compaction marks it in all of them before [`locate`] opens any: a
/// database busy past its timeout, or one that
/// cannot be read, fails the hook there (#455), and the hook could be
/// stopped while it waits. A database that does not know the session
/// has nothing to reopen, and its mark goes with the next start on it
/// ([`take_compactions`]); one that does, the session's or another that
/// gave the conversation something too, opens its window. A folder on
/// the way that cannot be read leaves out only what it hides: [`locate`]
/// fails on it if it matters. Found from `cwd`, they leave out a database
/// the session worked in elsewhere (one below, in a nested repository it
/// left, or beside): the hook adds the ones it noted (`session_dbs`).
fn candidates(cwd: &Path, db: Option<&Path>) -> Vec<PathBuf> {
    if let Some(p) = db {
        return if p.is_file() {
            vec![p.to_owned()]
        } else {
            Vec::new()
        };
    }
    let mut all: Vec<PathBuf> = Vec::new();
    let git = location::git_set_by_env(cwd);
    let found = location::places(cwd, git.as_ref(), location::Reach::All)
        .list
        .into_iter()
        .filter_map(|f| f.ok().map(|f| f.db));
    for p in found {
        if !all.contains(&p) {
            all.push(p);
        }
    }
    all
}

/// The store of a hook of session `session` at `place` ([`locate`]), its
/// compactions taken ([`take_compactions`]), and the folder its git
/// readings come from. No wait for another connection's lock while it
/// opens goes past `until` ([`DB_WAIT`]), and its statements' waits add up
/// to what is left then (`Store::open_until`); with `whole`, none of them
/// goes past `until` either, to the hook's end (`Store::open_within`:
/// Codex's SessionEnd, [`Harness::db_wait`]).
fn open(
    place: Place,
    session: &str,
    until: Instant,
    whole: bool,
) -> Result<(PathBuf, Store, PathBuf)> {
    crate::guard_migration(&place.db, place.explicit, Some(until))?;
    let (branch, worktree) = crate::location_of(&place.dir)?;
    let actor = Actor {
        session_id: None,
        agent: None,
        branch,
        worktree,
    };
    let opened = if whole {
        Store::open_within(&place.db, actor, until)
    } else {
        Store::open_until(&place.db, actor, until)
    };
    let mut store = opened.with_context(|| format!("opening {}", place.db.display()))?;
    take_compactions(&place.db, &mut store, Some(session))?;
    Ok((place.db, store, place.dir))
}

/// Where compactions wait to open their context window (#449): next to
/// the database, as `files/` and `backups/`, in a folder of each database
/// file ([`marks_dir`]).
const COMPACTIONS_DIR: &str = "compactions";

/// The folder of the compaction marks of the database at `db`:
/// `compactions/<its file name>` beside it, so that two databases in one
/// folder never take each other's (the name is one the folder already
/// holds). By its own path ([`real_path`]): a hook given a link to the
/// database marks where the server given the database takes.
fn marks_dir(db: &Path) -> Option<PathBuf> {
    let db = real_path(db);
    Some(db.parent()?.join(COMPACTIONS_DIR).join(db.file_name()?))
}

/// A compaction waiting in [`marks_dir`] to open its context window: an
/// empty file named `<session>.<token>`, the Claude Code session's id in
/// hex ([`session_hex`]) and the compaction's own token
/// ([`compaction_token`]).
struct Mark {
    path: PathBuf,
    /// The Claude Code session's id.
    session: String,
    token: String,
}

/// The id of Claude Code session `session` in a mark's name (and in the
/// folder of the databases it worked in, `session_dbs`): trimmed, as the
/// database keeps it, in hex, so that any id makes a file name and no two
/// ids the same.
pub(crate) fn session_hex(session: &str) -> String {
    session.trim().bytes().map(|b| format!("{b:02x}")).collect()
}

/// The session id [`session_hex`] made `hex` from, if it made it: lower
/// case digits, two a byte, of UTF-8.
fn session_of_hex(hex: &str) -> Option<String> {
    let digit = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if hex.is_empty() || !hex.len().is_multiple_of(2) || !hex.bytes().all(digit) {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// A token no other compaction has: 32 hex digits, the process and the
/// time hashed with keys drawn at random.
fn compaction_token() -> String {
    use std::hash::{BuildHasher, RandomState};
    let seed = (std::process::id(), std::time::SystemTime::now());
    let a = RandomState::new().hash_one(seed);
    let b = RandomState::new().hash_one(seed);
    format!("{a:016x}{b:016x}")
}

/// Marks the compaction `token` of Claude Code session `session` (#449)
/// next to the database at `db`, which holds the context epoch: the
/// SessionStart hook after a compaction makes the mark before it opens
/// any database ([`candidates`]), so that if it fails there (a database
/// busy past its timeout, an error opening it, the hook stopped at its
/// time limit), the next hook of the session that opens the database takes
/// the compaction ([`take_compactions`]). A file made new, under a name no
/// other compaction has: one already there is this one's. A mark that
/// cannot be made is said on stderr; the hook still takes its compaction
/// itself if it gets that far.
fn mark_compaction(db: &Path, session: &str, token: &str) {
    let Some(dir) = marks_dir(db) else {
        return;
    };
    let mark = dir.join(format!("{}.{token}", session_hex(session)));
    let made = std::fs::create_dir_all(&dir).and_then(|()| {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&mark)
        {
            // This compaction's, made before.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            made => made.map(drop),
        }
    });
    if let Err(e) = made {
        eprintln!(
            "nomd: could not mark the compaction in {}: {e}",
            mark.display()
        );
    }
}

/// The compactions waiting next to the database at `db` ([`Mark`]): those
/// of Claude Code session `session`, or with `None` of every session. No
/// folder, none: the common case, one call to the system; the folder holds
/// only the marks not taken yet, normally none. A folder, or an entry of
/// it, that cannot be read fails (#449): a mark of the session may be
/// there, and whoever went on would go by the context window its
/// conversation may have lost. An entry whose type cannot be told is taken
/// as a mark; what is not one (another name, not a file) is left alone.
fn waiting_marks(db: &Path, session: Option<&str>) -> Result<Vec<Mark>> {
    let Some(dir) = marks_dir(db) else {
        return Ok(Vec::new());
    };
    let unreadable = |e: std::io::Error| {
        anyhow!(
            "could not read the compactions waiting in {} ({e}): a compaction may be waiting \
             there, so nomd cannot tell whether the conversation lost what it was given, and \
             does not go on as if it had not; make the folder readable",
            dir.display()
        )
    };
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        // No folder, or something that is no folder on the way to it:
        // nothing below it.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(e) => return Err(unreadable(e)),
    };
    let only = session.map(session_hex);
    let mut marks = Vec::new();
    for entry in entries {
        let entry = entry.map_err(unreadable)?;
        let name = entry.file_name();
        let Some((hex, token)) = name.to_str().and_then(|n| n.split_once('.')) else {
            continue;
        };
        if token.is_empty() || only.as_deref().is_some_and(|o| o != hex) {
            continue;
        }
        match entry.file_type() {
            Ok(t) if !t.is_file() => continue,
            // Taken, and removed, since the folder was read.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            _ => {}
        }
        let Some(session) = session_of_hex(hex) else {
            continue;
        };
        marks.push(Mark {
            path: entry.path(),
            session,
            token: token.to_owned(),
        });
    }
    Ok(marks)
}

/// Takes the compactions waiting next to the database at `db` (#449,
/// [`waiting_marks`]): those of Claude Code session `session` before
/// anything works in its conversation (every hook that opens the
/// database, the MCP server at each call, the nomd its agent runs), of
/// every session at the start of one ([`maintenance`]). Each opens its
/// session's new context window once, recorded in the database with the
/// window ([`Store::take_compaction`]), however many processes take it;
/// only then does its mark go, which is cleanup: a process that finds no
/// mark finds the window open, and a mark left behind (the process died
/// before removing it, or could not) opens nothing again. A compaction of
/// a session the database does not know goes with nothing to open: the
/// session was unknown when it was marked, so nothing had been given to
/// its conversation here. Marks that cannot be read, or taken, fail: the
/// caller does not go on by a window the conversation may have lost.
///
/// With a session, the database is first noted as one it works in
/// (`session_dbs::note`), before anything is read or given from it: the
/// start after a later compaction marks it there too, wherever the session
/// is then.
pub(crate) fn take_compactions(db: &Path, store: &mut Store, session: Option<&str>) -> Result<()> {
    if let Some(session) = session {
        crate::session_dbs::note(session, db);
    }
    for mark in waiting_marks(db, session)? {
        store.take_compaction(&mark.session, &mark.token)?;
        match std::fs::remove_file(&mark.path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!(
                "nomd: could not remove the mark of a compaction already taken, {}: {e}",
                mark.path.display()
            ),
        }
    }
    Ok(())
}

/// PreToolUse on shell commands (#202, [`Harness::shell_tools`]): the rules whose
/// command trigger matches the command the agent is about to run, once
/// per conversation. It runs before every shell command, so it stays
/// cheap: no git where the `.git` entries lead to the database
/// ([`open_without_git`]; the actor has no branch: it writes only
/// deliveries), and nothing at all
/// for a command no rule names. A session the hooks did not open, or a
/// call without a command (a Monitor on a WebSocket), gets nothing.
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
fn command_rules(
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
    let (mut store, _) = open_without_git(cwd, db, session, until)?;
    if store.attach_session(session)?.is_none() && !harness.child_session(session) {
        return Ok(None);
    }
    store.set_agent(input.agent_id.clone());
    store.set_context_via(Some(Event::PreToolUse.name().to_owned()));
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
/// where the harness puts it, [`Harness::call_id`]): the session, and
/// the subagent when one makes it (#146). The MCP server reads it back
/// from the call's `_meta`: after a `/clear` its process goes on in
/// another session than the one it started in, and only the call says
/// which (#254). Also the folder git is read in for it ([`locate`]): the
/// server stays in the folder it started in, and what the call writes
/// takes the branch of the worktree the conversation is in (#454). No
/// output: the call goes on as Claude Code would let it. A session the
/// hooks did not open records nothing.
fn record_call(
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
    let (mut store, dir) = open_without_git(cwd, db, session, until)?;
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

/// The database for a hook of session `session` that runs before every
/// tool call it matches (#202, #254): found from the `.git` entries,
/// without starting git unless they lead to none or git's environment
/// sets the repository where they do not say ([`locate`]); the actor has no branch, so it
/// writes no events. Its compactions taken ([`take_compactions`]): the
/// rest of a turn compacted in the middle goes by the new window. Its
/// failure does not block the call (exit 1); the MCP server and the nomd
/// the agent runs take them themselves. With the folder git would be
/// read in. No wait for another connection's lock, finding the database
/// or opening it, goes past `until` ([`DB_WAIT`]), and its statements'
/// waits add up to what is left then (`Store::open_until`).
fn open_without_git(
    cwd: &Path,
    db: Option<PathBuf>,
    session: &str,
    until: Instant,
) -> Result<(Store, PathBuf)> {
    let place = locate(cwd, db, &[session], false, Some(until))?;
    crate::guard_migration(&place.db, place.explicit, Some(until))?;
    let mut store = Store::open_until(&place.db, Actor::default(), until)
        .with_context(|| format!("opening {}", place.db.display()))?;
    take_compactions(&place.db, &mut store, Some(session))?;
    Ok((store, place.dir))
}

fn context_output(event: Event, text: &str) -> Option<String> {
    (!text.is_empty()).then(|| {
        json!({
            "hookSpecificOutput": {
                "hookEventName": event.name(),
                "additionalContext": text,
            }
        })
        .to_string()
    })
}

/// The program a nomd hook runs.
pub(crate) const PROGRAM: &str = "nomd";

/// How a hook entry (one of a group's `hooks`) runs nomd's hook for an
/// event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `"command": "nomd", "args": ["hook", "<event>"]`: Claude Code
    /// (2.1.139 and newer) starts nomd itself, with no shell in between
    /// (#519). What `init --hooks` writes.
    Exec,
    /// `"command": "nomd hook <event>"`, no `args`: through a shell (`sh
    /// -c`; on Windows Git Bash, or PowerShell without it), which on
    /// Windows costs about 50 ms more per hook. What `init --hooks` wrote
    /// before #519.
    Shell,
}

/// Whether the hook entry `hook` runs nomd's hook for `event`, and in
/// which form.
fn form(hook: &serde_json::Value, event: Event) -> Option<Form> {
    let command = hook["command"].as_str()?.trim();
    let words = Harness::ClaudeCode.hook_args(event);
    match hook.get("args") {
        Some(args) => (command == PROGRAM && *args == json!(words)).then_some(Form::Exec),
        None => (command == format!("{PROGRAM} {}", words.join(" "))).then_some(Form::Shell),
    }
}

/// The hook entry `init --hooks` writes for `event`: exec form.
fn entry(event: Event) -> serde_json::Value {
    json!({
        "type": "command",
        "command": PROGRAM,
        "args": Harness::ClaudeCode.hook_args(event),
        "timeout": TIMEOUT.as_secs(),
    })
}

/// A nomd hook entry in shell form moved to exec form, in place: its other
/// fields (the timeout) kept, `args` right after `command`.
fn to_exec(hook: &mut serde_json::Value, event: Event) {
    let Some(fields) = hook.as_object() else {
        return;
    };
    let mut exec = serde_json::Map::new();
    for (key, value) in fields {
        if key == "command" {
            exec.insert(key.clone(), json!(PROGRAM));
            exec.insert(
                "args".to_owned(),
                json!(Harness::ClaudeCode.hook_args(event)),
            );
        } else {
            exec.insert(key.clone(), value.clone());
        }
    }
    *hook = serde_json::Value::Object(exec);
}

/// Whether Claude Code runs a group of `matcher` for the tool `name`, or
/// it is `name` itself (nomd's own `mcp__nomd__.*`): every tool with none,
/// blank or `*`; the names of a list split by `|` or `,` (`Bash|Monitor`);
/// a regular expression otherwise. One the regex crate cannot read (JavaScript's
/// lookahead) takes in none (#796): the group nomd then adds beside it is
/// added once and runs the hook twice at worst, while taking it as covering
/// could leave a tool without its rules and say nothing.
fn covers(matcher: Option<&str>, name: &str) -> bool {
    match matcher {
        None | Some("" | "*") => true,
        Some(m) if m == name => true,
        Some(m)
            if m.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ' | ',' | '|')) =>
        {
            m.split(['|', ',']).any(|n| n.trim() == name)
        }
        Some(m) => regex::Regex::new(m).is_ok_and(|r| r.is_match(name)),
    }
}

/// Whether a group of a hook group list (`hooks.<Event>`) runs nomd's hook
/// for `event`, in either form; with `matcher`, a group of that matcher
/// (the PreToolUse hook has several, #202) or of one that takes in what it
/// names ([`covers`]).
fn has_command(groups: &[serde_json::Value], event: Event, matcher: Option<&str>) -> bool {
    groups.iter().any(|g| {
        matcher.is_none_or(|m| covers(g["matcher"].as_str(), m))
            && g["hooks"]
                .as_array()
                .is_some_and(|hs| hs.iter().any(|h| form(h, event).is_some()))
    })
}

/// Whether Claude Code runs nomd's SessionStart hook for the worktree at
/// `root`: in its `.claude/settings.local.json` or `.claude/settings.json`
/// (where `init --hooks` writes), or in the user's `~/.claude/settings.json`.
/// The MCP server then leaves the guide to the start context (#82). Claude
/// Code's: [`Harness::start_hook_installed`] asks it for that harness.
pub fn start_hook_installed(root: &Path) -> bool {
    hook_installed(root, Event::SessionStart, None)
}

/// Whether nomd's PreToolUse hook on shell commands is installed for the
/// worktree at `root` (#202), where [`start_hook_installed`] looks: for
/// every tool of Claude Code's that runs one ([`Harness::shell_tools`]).
/// An install from before #264 has only `Bash`, and a command run with
/// PowerShell would pass without its rules.
pub fn shell_hook_installed(root: &Path) -> bool {
    Harness::ClaudeCode
        .shell_tools()
        .iter()
        .all(|&tool| hook_installed(root, Event::PreToolUse, Some(tool)))
}

/// What a rule's new triggers need when one of them is a shell command: the
/// hook on shell commands, which `init` installs only once a rule has a
/// command trigger (#202), but for Claude Code, where an install from
/// before #688 may lack it. In the usual order (hooks first, rule later) the
/// trigger would never fire, so where a harness's nomd hooks run for the
/// worktree at `root` without that one, it is added here (#708), alone.
/// The answer is the note that says so, or, where it was not added (no
/// nomd hooks there, a file nomd cannot merge into), what is missing and
/// the `init` that adds it. The CLI prints it and the MCP tools add it to
/// their answer, in the same words (#256, #62). Each harness is looked for
/// by its own hooks: Codex (#649), ZCode (#652), OpenCode's plugin (#651),
/// and Claude Code, also named when no harness's hooks are there. In a
/// project set up for Kimi Code, whose hooks cannot bring a rule before a
/// command (`kimi.rs`), the note says so; and in ZCode, where the user
/// turned that hook off, that it was left so. `db` is the rule's database:
/// where it is not the one the hooks at `root` open (another, given with
/// `--db`, which no hook carries), nothing is added, and the note says why.
/// Where only `NOMD_DB` names it and `root` has a database of its own, the
/// hooks open the rule's only if the harness has the variable too, which is
/// not known here: the hook is added, and a note says so (#796).
pub fn ensure_shell_hook(
    root: &Path,
    db: &Path,
    triggers: &[nomd_core::RuleTrigger],
) -> Option<String> {
    let command = triggers
        .iter()
        .any(|t| matches!(t, nomd_core::RuleTrigger::Command(_)));
    if !command {
        return None;
    }
    let own = location::find(root).ok().flatten();
    let set = std::env::var_os(crate::DB_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let by_env = set.is_some();
    let theirs = set.or_else(|| own.clone());
    if !theirs.as_deref().is_some_and(|t| same_file(t, db)) {
        let theirs = theirs.map_or_else(|| "none".to_owned(), |t| t.display().to_string());
        return Some(format!(
            "note: this command trigger will not fire in {}: the rule is in {}, and nomd's hooks \
             there open their own database ({theirs}); no hook was added",
            root.display(),
            db.display()
        ));
    }
    let claude = start_hook_installed(root);
    let codex = crate::codex::start_hook_installed(root);
    let opencode = crate::opencode::start_hook_installed(root);
    let zcode = crate::zcode::start_hook_installed(root);
    let kimi = crate::kimi::set_up(root);
    let mut added = Vec::new();
    let mut missing = Vec::new();
    // `then`: what the harness still asks for before it runs a new hook.
    let mut ensure = |harness: Harness,
                      hooks: bool,
                      add: fn(&Path) -> Result<PathBuf>,
                      run: &str,
                      then: &str| {
        // Named by its tools: the PreToolUse on nomd's own MCP tools was
        // taken for this one (#708).
        let hook = format!("PreToolUse on {}", harness.shell_tools().join(", "));
        let failed = match hooks.then(|| add(root)) {
            Some(Ok(path)) => {
                added.push(format!(
                    "{} ({hook}) in {}{then}",
                    harness.label(),
                    path.display()
                ));
                return;
            }
            Some(Err(e)) => format!(" (nomd could not add it now: {e:#})"),
            None => String::new(),
        };
        missing.push(format!("{hook}: run `{run}` to add it{failed}"));
    };
    if (claude || !(codex || opencode || zcode || kimi)) && !shell_hook_installed(root) {
        ensure(
            Harness::ClaudeCode,
            claude,
            add_shell_hook,
            "nomd init --hooks",
            "",
        );
    }
    if codex && !crate::codex::shell_hook_installed(root) {
        ensure(
            Harness::Codex,
            true,
            crate::codex::add_shell_hook,
            "nomd init --harness codex",
            ", which Codex runs once the user reviews it there (/hooks), in a new session",
        );
    }
    if opencode && !crate::opencode::shell_hook_installed(root) {
        ensure(
            Harness::OpenCode,
            true,
            crate::opencode::add_shell_hook,
            "nomd init --harness opencode",
            ", from a new session on",
        );
    }
    let zcode_missing = zcode && !crate::zcode::shell_hook_installed(root);
    let zcode_off = zcode_missing
        .then(|| crate::zcode::shell_hook_off(root))
        .flatten();
    if zcode_missing && zcode_off.is_none() {
        ensure(
            Harness::ZCode,
            true,
            crate::zcode::add_shell_hook,
            "nomd init --harness zcode",
            ", which ZCode runs once the user trusts it there (zcode hooks trust), in a new session",
        );
    }
    let mut notes = Vec::new();
    if by_env && let Some(own) = own.filter(|own| !same_file(own, db)) {
        notes.push(format!(
            "note: the rule is in {}, which {} names: this command trigger fires in {} only where \
             the harness has that variable too; without it, nomd's hooks there open {}",
            db.display(),
            crate::DB_ENV,
            root.display(),
            own.display()
        ));
    }
    if !added.is_empty() {
        notes.push(format!(
            "note: this command trigger needs the hook that runs before shell commands, which \
             was not installed here; nomd added it: {}",
            added.join("; ")
        ));
    }
    if !missing.is_empty() {
        notes.push(format!(
            "note: this command trigger will not fire: the hook that runs before shell commands \
             is not installed here (a PreToolUse on mcp__nomd__ tools is another hook). Missing: {}",
            missing.join("; ")
        ));
    }
    if let Some(path) = zcode_off {
        notes.push(format!(
            "note: in ZCode this command trigger will not fire: the hook that runs before shell \
             commands is turned off in {} (enabled: false), and nomd left it so; it is the \
             user's to turn on",
            path.display()
        ));
    }
    if kimi {
        notes.push(
            "note: in Kimi Code this command trigger never brings the rule: its hooks pass no \
             context on before a command. Give the rule words too, or make it an always rule, if \
             it matters there"
                .to_owned(),
        );
    }
    (!notes.is_empty()).then(|| notes.join("\n"))
}

/// Adds the hook on shell commands to the `.claude/settings.local.json` of
/// the worktree at `root`, for each tool no hook of nomd's runs for in any
/// of Claude Code's files ([`hook_installed`]), and nothing else: what
/// `init --hooks` writes besides may be in another of them. The file, which
/// it returns, keeps its byte order mark (#576).
fn add_shell_hook(root: &Path) -> Result<PathBuf> {
    let path = root.join(".claude").join("settings.local.json");
    let raw = crate::codex::read_or_empty(&path)?;
    let mut settings =
        parse_settings(&raw).with_context(|| format!("{} is not valid JSON", path.display()))?;
    let event = Event::PreToolUse;
    let groups = event_groups(settings_hooks(&mut settings)?, event)?;
    for &tool in Harness::ClaudeCode.shell_tools() {
        if !hook_installed(root, event, Some(tool)) {
            groups.push(group(event, Some(tool)));
        }
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let bom = if raw.starts_with('\u{feff}') {
        "\u{feff}"
    } else {
        ""
    };
    let text = format!("{bom}{}\n", serde_json::to_string_pretty(&settings)?);
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

fn hook_installed(root: &Path, event: Event, matcher: Option<&str>) -> bool {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    let files = [
        Some(root.join(".claude").join("settings.local.json")),
        Some(root.join(".claude").join("settings.json")),
        home.map(|h| h.join(".claude").join("settings.json")),
    ];
    files.into_iter().flatten().any(|f| {
        std::fs::read_to_string(&f)
            .ok()
            .and_then(|raw| parse_settings(&raw).ok())
            .and_then(|v| v["hooks"][event.name()].as_array().cloned())
            .is_some_and(|groups| has_command(&groups, event, matcher))
    })
}

/// A Claude Code settings file's text as JSON, read as Claude Code reads
/// it (#375, #576): without the byte order mark an editor may put at its
/// start (U+FEFF: `Set-Content -Encoding UTF8` in PowerShell 5.1), which
/// is not whitespace to the parser; and empty, or only whitespace (a file
/// made by `touch` or `New-Item`), as a file with no settings, an empty
/// object.
pub fn parse_settings(raw: &str) -> serde_json::Result<serde_json::Value> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(text)
}

/// What [`install`] changed in the settings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Installed {
    /// Hook groups added: an event, or a PreToolUse matcher, that had no
    /// nomd hook.
    pub added: usize,
    /// nomd hooks moved from shell form to exec form (#519).
    pub converted: usize,
}

/// The `hooks` object of the settings, made if missing.
fn settings_hooks(
    settings: &mut serde_json::Value,
) -> Result<&mut serde_json::Map<String, serde_json::Value>> {
    settings
        .as_object_mut()
        .context("the settings file is not a JSON object")?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("\"hooks\" in the settings file is not a JSON object")
}

/// The groups of `event` in the `hooks` object, made if missing.
fn event_groups(
    hooks: &mut serde_json::Map<String, serde_json::Value>,
    event: Event,
) -> Result<&mut Vec<serde_json::Value>> {
    hooks
        .entry(event.name())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .with_context(|| format!("hooks.{} is not a JSON array", event.name()))
}

/// The hook group nomd writes for `event`, under `matcher`.
fn group(event: Event, matcher: Option<&str>) -> serde_json::Value {
    let mut group = json!({ "hooks": [entry(event)] });
    if let Some(m) = matcher {
        group["matcher"] = json!(m);
    }
    group
}

/// Hook settings for Claude Code, merged into the JSON object `settings`,
/// in exec form ([`Form::Exec`], #519). Existing nomd hooks stay where they
/// are; those in shell form, from an earlier `init --hooks`, move to exec
/// form in place, not beside it: the two forms are two commands, and
/// Claude Code would run both. Other hooks are kept.
///
/// The PreToolUse hook on shell commands ([`Harness::shell_tools`]) is one
/// of them whether or not a rule has a command trigger (#202): it also says
/// which conversation runs each nomd (#525). The owner chose that over its
/// cost, about 21 ms per command (#688). The events are Claude Code's
/// ([`Harness::events`]): all of them.
pub fn install(settings: &mut serde_json::Value) -> Result<Installed> {
    let hooks = settings_hooks(settings)?;
    let mut done = Installed::default();
    for event in Harness::ClaudeCode.events() {
        let groups = event_groups(hooks, event)?;
        // Every group's, also of a matcher this install does not add.
        for hook in groups
            .iter_mut()
            .filter_map(|g| g.get_mut("hooks").and_then(|h| h.as_array_mut()))
            .flatten()
        {
            if form(hook, event) == Some(Form::Shell) {
                to_exec(hook, event);
                done.converted += 1;
            }
        }
        for matcher in event.matchers() {
            if has_command(groups, event, matcher) {
                continue;
            }
            groups.push(group(event, matcher));
            done.added += 1;
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #449: a mark's name gives back the session it was made for, the id
    /// trimmed as the database keeps it; what [`session_hex`] did not make
    /// is no session.
    #[test]
    fn a_compaction_mark_names_its_session() {
        for id in ["s", "3f2c9a1e-0b7d-4c55-9e0a-2d5f6c7b8a90", "sessão/1 . x"] {
            assert_eq!(session_of_hex(&session_hex(id)).as_deref(), Some(id));
        }
        assert_eq!(session_hex(" s\n"), session_hex("s"));
        assert_eq!(session_hex("s"), "73");
        for hex in ["", "7", "7g", "+7", "7A", "ff"] {
            assert_eq!(session_of_hex(hex), None, "{hex}");
        }
        let (a, b) = (compaction_token(), compaction_token());
        assert_ne!(a, b);
        assert_eq!(a.len(), 32);
        assert!(!a.contains('.'));
    }

    /// #644 (review of 053de1e): a link to the database, given for it
    /// (`--db alias.db`), is the database to what nomd keeps beside it: the
    /// MCP servers that work in its sessions keep one list, and the
    /// compactions wait in one folder, its own, beside the database. On
    /// Windows, skipped where this user may not make a link (no Developer
    /// Mode, not an administrator: ERROR_PRIVILEGE_NOT_HELD, 1314).
    #[test]
    fn a_link_to_the_database_is_the_database() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("state.db");
        std::fs::write(&db, "").unwrap();
        let alias = tmp.path().join("alias.db");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&db, &alias);
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&db, &alias);
        match linked {
            Err(e) if cfg!(windows) && e.raw_os_error() == Some(1314) => {
                eprintln!("a_link_to_the_database_is_the_database skipped: no link here ({e})");
                return;
            }
            linked => linked.unwrap(),
        }
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        assert_eq!(real_path(&alias), real.join("state.db"));
        let owners = |p: &Path| crate::owners::Owners::of(p).unwrap().dir().to_owned();
        assert_eq!(owners(&alias), owners(&db));
        assert_eq!(owners(&alias), real.join("owners").join("state.db"));
        assert_eq!(marks_dir(&alias), marks_dir(&db));
        assert_eq!(
            marks_dir(&alias),
            Some(real.join(COMPACTIONS_DIR).join("state.db"))
        );
    }

    #[test]
    fn the_start_notes_stay_within_their_room() {
        assert_eq!(attention(&[]), "");
        let few = attention(&["one".to_owned(), "two".to_owned()]);
        assert_eq!(few, "## needs attention (nomd verify)\n- one\n- two\n");
        // Many notes (#244): those that fit, then how many did not.
        let notes: Vec<String> = (0..100)
            .map(|n| format!("warning [branches]: branch number {n} was never merged"))
            .collect();
        let many = attention(&notes);
        assert!(utf16_len(&many) <= ATTENTION_CHARS, "{many}");
        assert!(
            many.contains("- warning [branches]: branch number 0 "),
            "{many}"
        );
        assert!(many.ends_with(" more: run nomd verify\n"), "{many}");
    }

    /// The most a wait with a deadline (0.3 s in these tests) may take:
    /// just under the least one without it does, SQLite's busy timeout
    /// (5 s). A loaded machine went past a limit of 2 s (#755).
    const UNDER_A_BUSY_TIMEOUT: Duration = Duration::from_millis(4900);

    /// #476: a hook waits for the locks on its database no longer than
    /// its deadline ([`DB_WAIT`] from its start, in a hook), opening it and
    /// finding it: here another connection holds it the whole time, and
    /// each wait lasted a whole busy timeout (5 s) without the deadline.
    #[test]
    fn a_hook_waits_for_its_database_no_longer_than_its_deadline() {
        let tmp = tempfile::tempdir().unwrap();
        let soon = || Instant::now() + Duration::from_millis(300);
        let quick = |what: &str, started: Instant, err: anyhow::Error| {
            let took = started.elapsed();
            assert!(
                format!("{err:#}").contains("database is locked"),
                "{what}: {err:#}"
            );
            assert!(took < UNDER_A_BUSY_TIMEOUT, "{what}: {took:?}");
        };

        // An old database, whose write lock another connection holds, as
        // one migrating it would.
        let old = tmp.path().join("old.db");
        let held = rusqlite::Connection::open(&old).unwrap();
        held.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
            .unwrap();
        for sql in &db::MIGRATIONS[..10] {
            held.execute_batch(sql).unwrap();
        }
        held.pragma_update(None, "user_version", 10).unwrap();
        held.execute_batch("BEGIN IMMEDIATE").unwrap();
        let place = Place {
            db: old.clone(),
            dir: tmp.path().to_owned(),
            explicit: true,
        };
        let started = Instant::now();
        let Err(err) = open(place, "s", soon(), false) else {
            panic!("opened");
        };
        quick("the hooks' open", started, err);
        let started = Instant::now();
        let Err(err) = open_without_git(tmp.path(), Some(old), "s", soon()) else {
            panic!("opened");
        };
        quick("the open before a tool call", started, err);
        held.execute_batch("ROLLBACK").unwrap();

        // The nearest of two databases on the way up, held whole: asked
        // whether it knows the session.
        let inner = tmp.path().join("sub");
        let mut found = Vec::new();
        for dir in [tmp.path(), inner.as_path()] {
            let db = dir.join(".nomd").join("state.db");
            std::fs::create_dir_all(db.parent().unwrap()).unwrap();
            drop(Store::open(&db, Actor::default()).unwrap());
            found.push(db);
        }
        let whole = rusqlite::Connection::open(&found[1]).unwrap();
        whole
            .execute_batch(
                "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
                 UPDATE sessions SET ended_at = ended_at;",
            )
            .unwrap();
        let started = Instant::now();
        let Err(err) = locate(&inner, None, &["s"], false, Some(soon())) else {
            panic!("found");
        };
        quick("the search for the session's database", started, err);
    }

    /// #476: before a hook opens a database it found by itself, the guard
    /// of a development build (`guard_migration`, #165), which this test
    /// binary is, looks at its version no longer than the hook's deadline
    /// either: here another connection holds an old database whole, and
    /// the look lasted a whole busy timeout (5 s). A database given with
    /// --db, as the other tests give it, skips the guard. Let go, the
    /// guard reads the version and refuses to migrate it.
    #[test]
    fn a_hooks_migration_guard_waits_no_longer_than_its_deadline() {
        if std::env::var_os(crate::ALLOW_MIGRATE_ENV).is_some_and(|v| v == "1") {
            eprintln!(
                "a_hooks_migration_guard_waits_no_longer_than_its_deadline skipped: no guard"
            );
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(".nomd").join("state.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let whole = rusqlite::Connection::open(&path).unwrap();
        whole
            .pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
            .unwrap();
        for sql in &db::MIGRATIONS[..10] {
            whole.execute_batch(sql).unwrap();
        }
        whole.pragma_update(None, "user_version", 10).unwrap();
        whole
            .execute_batch(
                "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
                 UPDATE meta SET value = value;",
            )
            .unwrap();
        let found = || Place {
            db: path.clone(),
            dir: tmp.path().to_owned(),
            explicit: false,
        };
        let soon = || Instant::now() + Duration::from_millis(300);
        let quick = |what: &str, started: Instant, err: anyhow::Error| {
            let took = started.elapsed();
            let said = format!("{err:#}");
            assert!(
                said.contains("reading the schema version") && said.contains("database is locked"),
                "{what}: {said}"
            );
            assert!(took < UNDER_A_BUSY_TIMEOUT, "{what}: {took:?}");
        };
        let started = Instant::now();
        let Err(err) = open(found(), "s", soon(), false) else {
            panic!("opened");
        };
        quick("the hooks' open", started, err);
        let started = Instant::now();
        let Err(err) = open_without_git(tmp.path(), None, "s", soon()) else {
            panic!("opened");
        };
        quick("the open before a tool call", started, err);
        drop(whole);
        let Err(err) = open(found(), "s", Instant::now() + DB_WAIT, false) else {
            panic!("opened");
        };
        assert!(format!("{err:#}").contains("development build"), "{err:#}");
    }

    /// #476: a hook's writes wait for another connection's lock what its
    /// deadline left once its database was open, all together: each one
    /// waited a whole busy timeout (5 s) before, past [`DB_WAIT`], and a
    /// hook with several writes went on towards Claude Code's limit. Here
    /// another connection holds the write lock of a current database the
    /// whole time: the hook opens it (in WAL a read waits for no writer),
    /// and the session's creation, the first write of the start and of the
    /// message's hook, gives up by the deadline; the next write, at once.
    /// So does the record of a tool call, the hook before it runs. How the
    /// time between the writes is not taken from it is in nomd-core
    /// (`a_store_opened_with_a_deadline_waits_what_it_left_in_all`).
    #[test]
    fn a_hooks_writes_wait_for_a_lock_no_longer_than_its_deadline() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        let mut store = Store::open(&path, Actor::default()).unwrap();
        let opener = Harness::ClaudeCode.hook_opener();
        store.open_session(Some("s"), opener).unwrap();
        drop(store);
        let holder = rusqlite::Connection::open(&path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let soon = || Instant::now() + Duration::from_millis(300);
        let quick = |what: &str, started: Instant, err: anyhow::Error| {
            let took = started.elapsed();
            assert!(
                format!("{err:#}").contains("database is locked"),
                "{what}: {err:#}"
            );
            assert!(took < UNDER_A_BUSY_TIMEOUT, "{what}: {took:?}");
        };

        let place = Place {
            db: path.clone(),
            dir: tmp.path().to_owned(),
            explicit: true,
        };
        let started = Instant::now();
        let (_, mut store, _) = open(place, "new", soon(), false).unwrap();
        let err = store.open_session(Some("new"), opener).unwrap_err();
        quick("the session's creation", started, err.into());
        assert!(store.attach_session("s").unwrap().is_some());
        let started = Instant::now();
        let err = store.set_turn_open(true).unwrap_err();
        quick("the next write", started, err.into());

        let started = Instant::now();
        let Err(err) = record_call(
            tmp.path(),
            Some(path.clone()),
            "s",
            Some("toolu_476"),
            &Input::default(),
            soon(),
        ) else {
            panic!("recorded");
        };
        quick("the record of a tool call", started, err);
        holder.execute_batch("ROLLBACK").unwrap();
    }

    #[test]
    fn a_refused_hook_is_told_by_the_words_of_its_command_line() {
        let words = |line: &str| invoked(line.split(' ').map(OsString::from));
        let event = |e: &str| Some(Some(e.to_owned()));
        assert_eq!(words("nomd hook stop"), event("stop"));
        assert_eq!(words("nomd --db x.db hook new --flag"), event("new"));
        assert_eq!(words("nomd hook --db= stop"), event("stop"));
        assert_eq!(words("nomd hook --db hook"), Some(None));
        assert_eq!(words("nomd hook"), Some(None));
        assert_eq!(words("nomd --db hook stop"), None);
        assert_eq!(words("nomd add hook"), None);
        assert_eq!(words("nomd"), None);
    }

    /// #648: `--harness` takes its word, before the event or after it (the
    /// last one given, if more than one), and the word is what [`refused`]
    /// reads; whether it comes after the event, which is refused.
    #[test]
    fn a_refused_hook_names_its_harness() {
        let line = |line: &str| line.split(' ').map(OsString::from).collect::<Vec<_>>();
        let event = |e: &str| Some(Some(e.to_owned()));
        let named = |h: Option<&str>, after_event: bool| {
            Some(NamedHarness {
                name: h.map(str::to_owned),
                after_event,
            })
        };
        for (args, e, h) in [
            (
                "nomd hook --harness foo prompt",
                "prompt",
                named(Some("foo"), false),
            ),
            (
                "nomd hook prompt --harness foo",
                "prompt",
                named(Some("foo"), true),
            ),
            (
                "nomd hook --harness=kimi stop",
                "stop",
                named(Some("kimi"), false),
            ),
            (
                "nomd hook stop --harness=kimi",
                "stop",
                named(Some("kimi"), true),
            ),
            (
                "nomd --db x.db hook --harness codex new",
                "new",
                named(Some("codex"), false),
            ),
            (
                "nomd hook --db x.db --harness codex prompt",
                "prompt",
                named(Some("codex"), false),
            ),
            (
                "nomd hook --harness kimi prompt --harness codex",
                "prompt",
                named(Some("codex"), true),
            ),
            ("nomd hook prompt --harness", "prompt", named(None, true)),
            ("nomd hook stop", "stop", None),
            // A `--harness` is never the value of the option before it
            // (review of 9fab4ef), in either form, before the event or
            // after it.
            (
                "nomd hook prompt --db --harness=codex",
                "prompt",
                named(Some("codex"), true),
            ),
            (
                "nomd hook prompt --db --harness codex",
                "prompt",
                named(Some("codex"), true),
            ),
            (
                "nomd hook --db --harness=codex prompt",
                "prompt",
                named(Some("codex"), false),
            ),
            (
                "nomd hook --db --harness codex prompt",
                "prompt",
                named(Some("codex"), false),
            ),
            (
                "nomd --db --harness=kimi hook stop",
                "stop",
                named(Some("kimi"), false),
            ),
            (
                "nomd hook --harness --harness=kimi prompt",
                "prompt",
                named(Some("kimi"), false),
            ),
        ] {
            assert_eq!(invoked(line(args)), event(e), "{args}");
            assert_eq!(invoked_harness(line(args)), h, "{args}");
        }
        assert_eq!(invoked(line("nomd hook --harness")), Some(None));
        assert_eq!(
            invoked_harness(line("nomd hook --harness")),
            named(None, false)
        );
    }

    /// #648: the message as Kimi Code sends it, a list of parts: its text
    /// parts, one line apart; the call's id in `tool_call_id`, read for
    /// Kimi Code only.
    #[test]
    fn the_input_of_kimi_code_is_read() {
        let input = parse_input(
            r#"{"hook_event_name":"UserPromptSubmit","session_id":"session_abc",
                "session_title":"Fix the login page","client_type":"kimi_code_cli",
                "cwd":"/p","agent_id":"main",
                "prompt":[{"type":"text","text":"see #12"},{"type":"image","url":"x.png"},
                          {"type":"text","text":"and #13"}]}"#,
        )
        .unwrap();
        assert_eq!(input.prompt.as_deref(), Some("see #12\nand #13"));
        assert_eq!(input.agent_id, None, "the main conversation (#745)");
        assert_eq!(input.session_id.as_deref(), Some("session_abc"));
        for (prompt, read) in [
            (r#""plain""#, Some("plain")),
            (r#"[{"type":"image","url":"x.png"}]"#, None),
            ("[]", None),
            (r#"{"type":"text","text":"x"}"#, None),
            (r#"[{"type":"text","text":7}]"#, None),
            ("null", None),
        ] {
            let input = parse_input(&format!(r#"{{"session_id":"s","prompt":{prompt}}}"#)).unwrap();
            assert_eq!(input.prompt.as_deref(), read, "{prompt}");
        }
        let call = parse_input(
            r#"{"session_id":"s","tool_name":"mcp__nomd__show","tool_call_id":"call_1"}"#,
        )
        .unwrap();
        assert_eq!(call.call_id(Harness::Kimi), Some("call_1"));
        assert_eq!(call.call_id(Harness::ClaudeCode), None);
        let call = parse_input(r#"{"session_id":"s","tool_use_id":"toolu_1","tool_call_id":"c"}"#)
            .unwrap();
        assert_eq!(call.call_id(Harness::ClaudeCode), Some("toolu_1"));
        assert_eq!(call.call_id(Harness::Codex), Some("toolu_1"));
        assert_eq!(call.call_id(Harness::Kimi), Some("c"));
    }

    /// #334: half of a UTF-16 pair, escaped alone, is U+FFFD; a whole pair,
    /// an escaped backslash before `u` and other escapes stay as they are.
    #[test]
    fn a_lone_surrogate_is_mended_and_nothing_else() {
        // `U+` for a backslash and `u`, so that no tool reading this file
        // takes the escapes for the characters they stand for.
        let json = |s: &str| s.replace("U+", "\\u");
        let mend = |s: &str| mend_surrogates(&json(s)).into_owned();
        for kept in [
            r#"{"prompt":"oi U+d83dU+de00 fim"}"#,
            r#"{"prompt":"\\ud83d is text"}"#,
            r#"{"prompt":"U+00e9 \n \"x\" \/"}"#,
            r#"{"prompt":"U+D83DU+DE00"}"#,
            r#"{"prompt":"U+12"}"#,
            "{\"prompt\":\"não 😀\"}",
            r#""ends in \"#,
            r#""ends in U+d8"#,
            "",
        ] {
            let kept = json(kept);
            let same = mend_surrogates(&kept);
            assert!(matches!(same, std::borrow::Cow::Borrowed(_)), "{kept}");
        }
        assert_eq!(mend(r#""\"U+d83d\"""#), json(r#""\"U+fffd\"""#));
        assert_eq!(mend(r#""U+d83dU+0041""#), json(r#""U+fffdU+0041""#));
        assert_eq!(mend(r#""oi U+d83d fim""#), json(r#""oi U+fffd fim""#));
        assert_eq!(mend(r#""U+de00 é U+D83D""#), json(r#""U+fffd é U+fffd""#));
        assert_eq!(
            mend(r#""U+d83dU+d83dU+de00""#),
            json(r#""U+fffdU+d83dU+de00""#)
        );
        assert_eq!(mend(r#""U+d83d\n""#), json(r#""U+fffd\n""#));
        assert_eq!(mend(r#""\\U+d83d""#), json(r#""\\U+fffd""#));
        assert_eq!(mend(r#""U+d83d"#), json(r#""U+fffd"#));
    }

    /// #334: input serde_json refused, or one field in another shape,
    /// failed the whole hook; only what cannot be read at all is refused.
    #[test]
    fn the_hook_input_is_read_field_by_field() {
        let lone = r#"{"session_id":"s1","prompt":"oi U+d83d fim"}"#.replace("U+", "\\u");
        let input = parse_input(&lone).unwrap();
        assert_eq!(input.prompt.as_deref(), Some("oi \u{fffd} fim"));
        assert_eq!(input.session_id.as_deref(), Some("s1"));
        let input = parse_input(
            r#"{"session_id":"s1","stop_hook_active":null,"prompt":["a"],"cwd":7,"more":{}}"#,
        )
        .unwrap();
        assert!(!input.stop_hook_active);
        assert_eq!((input.prompt, input.cwd), (None, None));
        assert!(
            parse_input(r#"{"stop_hook_active":true}"#)
                .unwrap()
                .stop_hook_active
        );
        assert!(parse_input(" \n").unwrap().session_id.is_none());
        for bad in [
            "not json",
            r#"{"session_id":"s1""#,
            "\"text\"",
            "12",
            r#"{"a":"\"#,
        ] {
            let e = parse_input(bad).unwrap_err();
            assert!(e.downcast_ref::<BadInput>().is_some(), "{bad}: {e:#}");
        }
    }

    /// #375: a settings file with a byte order mark, empty or only
    /// whitespace is read as Claude Code reads it; anything else that is
    /// not JSON is still refused.
    #[test]
    fn a_settings_file_is_read_with_its_bom_and_empty() {
        let hooks = json!({"hooks": {"Stop": []}});
        for raw in [
            "{\"hooks\":{\"Stop\":[]}}",
            "\u{feff}{\"hooks\":{\"Stop\":[]}}",
            "\u{feff}\r\n  {\"hooks\":{\"Stop\":[]}}\r\n",
        ] {
            assert_eq!(parse_settings(raw).unwrap(), hooks, "{raw:?}");
        }
        for raw in ["", "\u{feff}", " \r\n\t", "\u{feff}\n"] {
            assert_eq!(parse_settings(raw).unwrap(), json!({}), "{raw:?}");
        }
        for raw in ["{", "\u{feff}{\"hooks\":", "\u{feff}\u{feff}{}", "x"] {
            assert!(parse_settings(raw).is_err(), "{raw:?}");
        }
    }
}

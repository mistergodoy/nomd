//! Claude Code hooks: `nomd hook <event>`, with the event's JSON on stdin.
//!
//! Other harnesses copied the format (Codex, Kimi Code, ZCode), and run
//! the same hooks as `nomd hook --harness <h> <event>` (#647, #648): what
//! differs from one to another (the shell tools, the field of the call's
//! id, the messages a harness writes itself, the transcript's format) comes
//! from `harness.rs`, never from the fields of the input. The input is read
//! the same for all: the message (`prompt`) as a string, or as a list of
//! parts whose text ones are joined (Kimi Code, `prompt_text`).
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
//!   epoch) gets only what is new (`Store::context_start_within` with
//!   `resume`). While it runs, the session's folder of nomd's own holds its
//!   mark (`session_dbs::start_begins`, #700), for the first message to
//!   wait for, until its output is written ([`finished`]). Before it builds
//!   its context it decides, against that message, whether it gives it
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
//! Everything a hook sends the agent is recorded in `injections` first,
//! so the session page shows exactly what reached it (#103): the context
//! records itself as it is built, and what the hook adds (the `nomd
//! verify` notes, the Stop request) goes through `Store::record_text`.
//! A test checks that what each hook sent equals what it recorded. Three
//! warnings go unrecorded, since there is no database open to record them in:
//! that there is none (`NO_DATABASE`), that a newer nomd migrated it
//! (`OUTDATED`, #200), and that git did not answer, so that nomd cannot
//! tell the branch (`git_failed`, #341).
//!
//! Each hook run but `pre-tool-use` also goes into the session's log
//! (`calls`, #499, `nomd_core::session_log`): the event (the start with
//! its source), the message for `prompt`, the subagent's type for
//! `subagent-start` and `subagent-stop`, and the commits HEAD moved by
//! since the session's previous hook (`git::head_moves`), with the time
//! and the last event of when it started.
//!
//! Where a hook works is in `place`, what it reads in `input`, what each event
//! does in `events` (before a tool call, in `tool_calls`), what it says besides
//! the context in `notes` and how it ends in `outcome`; the compactions it
//! takes are in `compactions`, the wait for a start still running in `starts`,
//! a command line clap refused in `command_line`, and the settings that install
//! the hooks in `settings`.
//!
//! [`candidates`]: place::candidates
//! [`wait_for_start`]: starts::wait_for_start
//! [`missed_start`]: starts::missed_start
//! [`LATE_START`]: starts::LATE_START
//! [`TOLD_START`]: starts::TOLD_START
//! [`judge_failed`]: notes::judge_failed
//! [`owner_notice`]: notes::owner_notice
//! [`SUBAGENT_GUIDE`]: notes::SUBAGENT_GUIDE

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, anyhow};
use clap::ValueEnum;
use nomd_core::git;

use crate::harness::Harness;

mod command_line;
mod compactions;
mod events;
mod input;
mod notes;
mod outcome;
mod place;
mod settings;
mod starts;
mod tool_calls;

pub use command_line::{bare, invoked, invoked_harness, misplaced_harness, refused};
pub(crate) use compactions::{session_hex, take_compactions};
pub use notes::subagent_guide;
pub(crate) use notes::{attention, maintenance};
pub(crate) use outcome::NoDatabase;
pub use place::DB_WAIT;
pub(crate) use place::{Place, locate, real_path, same_file};
pub use settings::{
    Installed, TIMEOUT, ensure_shell_hook, install, parse_settings, start_hook_installed,
};
pub(crate) use settings::{NOMD_TOOLS, PROGRAM};
pub(crate) use starts::{START_TAIL, START_WAIT, gate};

use compactions::{mark_compaction, mark_compactions};
use events::{Entry, Run};
use input::{BadInput, Input, read_input};
use outcome::{Pending, context_output, finished, respond};
use place::{Opened, open};
use starts::{gate_open, gates};
use tool_calls::{command_rules, record_call};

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

pub fn run(event: Event, harness: Harness, db: Option<PathBuf>) -> ExitCode {
    answer(event, harness, db, read_input())
}

/// Runs the hook of `event` on its `input`, writes what it says and ends it
/// ([`finished`]): its exit code.
fn answer(event: Event, harness: Harness, db: Option<PathBuf>, input: Result<Input>) -> ExitCode {
    let mut pending = Pending::default();
    let mut result = input.and_then(|input| handle(event, harness, db, &input, &mut pending));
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

/// What the hook of `event` says, for the agent or the user. What waits for its
/// output to be written goes in `pending`, for the caller to end with
/// ([`finished`]).
fn handle(
    event: Event,
    harness: Harness,
    db: Option<PathBuf>,
    input: &Input,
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
            command_rules(&cwd, db, session, input, harness, until)
        } else {
            record_call(&cwd, db, session, input.call_id(harness), input, until)
        };
    }
    match (event, &input.agent_id) {
        (Event::SubagentStart | Event::SubagentStop, None) => return Ok(None),
        // A subagent's turn is not the session's, nor is its context
        // window.
        (Event::Stop | Event::PostCompact, Some(_)) if harness.runs_for_subagents(event) => {
            return Ok(None);
        }
        _ => {}
    }
    let source = input.source.as_deref();
    let compact =
        event == Event::PostCompact || event == Event::SessionStart && source == Some("compact");
    let compaction = compact.then(|| mark_compactions(&cwd, db.as_deref(), session));
    // A session that has just started (`startup`, or the one a /clear
    // opens) is new: no database knows it, so the nearest is its own, and
    // asking the others would only wait on, or fail by, one that is not
    // (#455).
    let new = event == Event::SessionStart && matches!(source, Some("startup" | "clear"));
    let asked: &[&str] = if new { &[] } else { &[session] };
    let place = locate(&cwd, db, asked, true, Some(until))?;
    // Found only with git, none of the candidates.
    if let Some((token, marked)) = &compaction
        && !marked.contains(&place.db)
    {
        mark_compaction(&place.db, session, token);
    }
    let explicit = place.explicit;
    // From here on, `dir` is where git is read: the event's folder, or the
    // worktree whose database knows the session (#261).
    let Opened { store, db, dir } = open(place, session, true, until, wait.whole)?;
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
    let mut run = Run {
        event,
        harness,
        session,
        input,
        store,
        db,
        explicit,
        dir,
        compaction: compaction.map(|(token, _)| token),
        began,
        began_at,
        entry: Entry::of(event),
        missed_start: false,
    };
    let out = match event {
        Event::SessionStart => run.session_start(pending.start.as_ref())?,
        Event::Prompt => run.message()?,
        Event::Stop => run.stop()?,
        Event::PreCompact => run.pre_compact()?,
        Event::PreToolUse => unreachable!("handled before the database is opened"),
        Event::SubagentStart => run.subagent_start()?,
        Event::SubagentStop => run.subagent_stop()?,
        Event::SessionEnd => run.session_end()?,
        Event::PostCompact => run.post_compact()?,
    };
    run.log(&mark);
    // Last (#706): they would take the processor, and the database's lock,
    // from the rest of this start.
    if event == Event::SessionStart {
        crate::upkeep::spawn(&mut run.store, &run.db, &run.dir);
    }
    if run.missed_start {
        pending.missed_start = Some(run.store);
    }
    Ok(out)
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

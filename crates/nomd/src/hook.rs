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
//!   subagent ([`SUBAGENT_GUIDE`](notes::SUBAGENT_GUIDE), #150), recorded in its conversation.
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
//! Where a hook works is in `place`, what it reads in `input`, how it ends in
//! `outcome`, the compactions it takes in `compactions`, the wait for a start
//! still running in `starts`, and the settings that install the hooks in
//! `settings`.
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

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, anyhow};
use clap::ValueEnum;
use nomd_core::context::{DEFAULT_COUNTER, PROMPT_BUDGET, Piece, START_BUDGET, START_CHARS};
use nomd_core::draft::Activity;
use nomd_core::session_log::{COMMITS_MAX, CallVia, JudgeRun, NewCall};
use nomd_core::{Store, git};
use serde_json::json;

use crate::harness::Harness;
use crate::session_dbs::{Decided, StartMark};

mod command_line;
mod compactions;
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

use compactions::{compaction_token, mark_compaction};
use input::{BadInput, Input, read_input};
use notes::{STOP_REASON, judge_failed, owner_notice};
use outcome::{GIT_CUT_SHORT, Pending, context_output, finished, respond};
use place::{candidates, open};
use starts::{
    LATE_START, TOLD_START, UNDECIDED_START, gate_open, gates, missed_start, wait_for_start,
};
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

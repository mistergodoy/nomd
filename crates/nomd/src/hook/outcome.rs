//! How a hook ends: what it prints, its exit code, and what it leaves to do once
//! its output is written.
//!
//! Context goes out as `hookSpecificOutput.additionalContext`, which
//! Claude Code passes on whole up to 10,000 characters: the start, the
//! longest, stays under `START_CHARS` with its `nomd verify` notes (#244),
//! measured as the harness measures ([`Harness::hook_limit`](crate::harness::Harness::hook_limit): Codex counts
//! bytes of UTF-8, #649). A hook waits for its database [`DB_WAIT`](super::place::DB_WAIT) in
//! all, or what the harness leaves it ([`Harness::db_wait`](crate::harness::Harness::db_wait): Codex kills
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
//! would block in Stop and PreToolUse too ([`refused`](super::command_line::refused), #289); a harness
//! this nomd does not know (`--harness`, hooks a newer one installed) fails
//! without blocking, whatever the event, as an event it does not know
//! does, which is what a nomd from before `--harness` takes the harness
//! for. Input the hook cannot read ([`BadInput`]: not JSON, no
//! `session_id`) exits 1 in the message's hook too: it comes the same when
//! the message is sent again (#334). Before that, little is refused: a
//! field in a shape nomd does not expect is absent (`lenient`), and half
//! an emoji's UTF-16 pair, escaped alone, is U+FFFD (`mend_surrogates`).

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use nomd_core::{Store, git};
use serde_json::json;

use super::Event;
use super::input::BadInput;
use super::starts::gate;

/// What a hook leaves to do once its output is written ([`finished`]).
#[derive(Default)]
pub(super) struct Pending {
    /// A SessionStart hook's mark that it runs (#700,
    /// `session_dbs::StartMark`).
    pub(super) start: Option<crate::session_dbs::StartMark>,
    /// The store of a message hook that says the start did not come
    /// ([`missed_start`](super::starts::missed_start)), to record that it was written (#707).
    pub(super) missed_start: Option<Store>,
}

/// The end of a hook, its output written ([`respond`], which panics if it
/// cannot) and flushed here. A start's mark goes only now (#700), so that
/// a message that saw it go finds the start's output out, as its records
/// say; before the mark goes, a test may hold it here ([`gate`]). The
/// notice that the start did not come counts as told only now (#707): a
/// hook that ends before leaves it for the next message, and so does one
/// that cannot record it, at worst told twice.
pub(super) fn finished(pending: Pending) {
    use std::io::Write as _;
    let Pending {
        start,
        missed_start,
    } = pending;
    if start.is_none() && missed_start.is_none() {
        return;
    }
    let flushed = std::io::stdout().flush();
    if let Some(mut store) = missed_start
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
pub(super) fn respond(event: Event, result: Result<Option<String>>) -> ExitCode {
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
pub(super) fn failure(event: Option<Event>) -> ExitCode {
    ExitCode::from(if event == Some(Event::Prompt) { 2 } else { 1 })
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
pub(crate) struct NoDatabase(pub(super) PathBuf);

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
pub(super) const GIT_CUT_SHORT: &str = "git did not end in the time this hook has for it, so the changed \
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

pub(super) fn context_output(event: Event, text: &str) -> Option<String> {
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

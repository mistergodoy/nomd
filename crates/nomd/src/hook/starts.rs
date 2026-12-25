//! The wait of a message for the starts of its session still running (#700), and
//! what is said of a start that did not come (#257).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nomd_core::{Store, location};

use super::settings::TIMEOUT;
use crate::harness::Harness;

/// What the message hook says when the start never reached the
/// conversation (#257), before the message's context. The `always` rules
/// come with that context; the rest of the start, from `todo`. Recorded as
/// [`Piece::MissedStart`](nomd_core::context::Piece::MissedStart).
const MISSED_START: &str = "nomd: the start of this session's nomd context did not reach this \
conversation (nomd's SessionStart hook failed, timed out or was still running), so it lacks \
nomd's usage guide, the project brief and the pending handoffs. Call the nomd tool todo: it \
brings what this conversation was not given (without the tool, `nomd context` prints the \
start).\n";

/// What the session's log says of a start that its message hook waited
/// for no more before it decided to give its context (#700,
/// `session_dbs::mark_late`): built for no one.
pub(super) const LATE_START: &str = "late: the message hook waited for this start no more, so it was not \
built, nor its notes given (Claude Code would have given them a turn late)";

/// What the session's log says of a start that found, when it would record
/// its context, that the message hook had told the conversation it did not
/// come (#707): it found no start running to wait for. Built for no one,
/// as a late one.
pub(super) const TOLD_START: &str = "late: the message hook found no start running and told the \
conversation this start did not come, so it was not built, nor its notes given";

/// What the session's log says of a start whose decision could not be
/// made (#700, `session_dbs::Decided::Failed`, said on stderr): it gives
/// nothing either.
pub(super) const UNDECIDED_START: &str = "late: this start could not record its decision to give its \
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
pub(super) fn wait_for_start(session: &str, latest: Instant) -> bool {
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
pub(super) fn gates() -> Option<PathBuf> {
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
pub(super) fn gate_open(name: &str) -> bool {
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
pub(super) fn missed_start(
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

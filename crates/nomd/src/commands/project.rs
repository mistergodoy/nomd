//! What every session starts from: the project's name, the brief, the objective and the handoffs.

use std::path::PathBuf;

use anyhow::Result;
use nomd_core::{Store, objective_version, render};

use super::{recorded, text_file};
use crate::harness;
use crate::output::{out, outln};

/// The text `--set`, `--file` or `--clear` gives what they replace; `None`
/// when none is given, to show it. A file with no text is refused, not
/// taken as `--clear` (#841).
fn given_text(set: Option<String>, file: Option<PathBuf>, clear: bool) -> Result<Option<String>> {
    if let Some(text) = set {
        return Ok(Some(text));
    }
    match file {
        Some(file) => text_file(&file).map(Some),
        None => Ok(clear.then(String::new)),
    }
}

/// Says what setting `what` to `text` did.
fn say_set(what: &str, text: &str, changed: bool) {
    let done = match changed {
        false => "unchanged",
        true if text.is_empty() => "cleared",
        true => "updated",
    };
    outln!("{what} {done}");
}

/// `nomd name` (#902): the name given or, said as such, the folder's.
pub(super) fn name(store: &mut Store, name: Option<String>, clear: bool) -> Result<()> {
    if let Some(name) = given_text(name, None, clear)? {
        say_set("name", &name, store.set_name(&name)?);
        return Ok(());
    }
    match (store.name()?, store.shown_name()?) {
        (Some(name), _) => outln!("{name}"),
        (None, Some(folder)) => {
            outln!("{folder}\n(the folder's name; to give another: nomd name \"NAME\")");
        }
        (None, None) => outln!("(no name yet: nomd name \"NAME\")"),
    }
    Ok(())
}

/// `nomd brief`.
pub(super) fn brief(
    store: &mut Store,
    set: Option<String>,
    file: Option<PathBuf>,
    clear: bool,
) -> Result<()> {
    if let Some(text) = given_text(set, file, clear)? {
        say_set("brief", &text, store.set_brief(&text)?);
        return Ok(());
    }
    match store.brief()? {
        Some(b) => outln!("{b}"),
        None => outln!("(no brief yet: nomd brief --set TEXT or --file PATH)"),
    }
    Ok(())
}

/// `nomd objective`: shown with its version, which a reading of a decision
/// against it names (`add --objective-version`, #668).
pub(super) fn objective(
    store: &mut Store,
    set: Option<String>,
    file: Option<PathBuf>,
    clear: bool,
) -> Result<()> {
    if let Some(text) = given_text(set, file, clear)? {
        say_set("objective", &text, store.set_objective(&text)?);
        return Ok(());
    }
    match store.objective()? {
        Some(o) => outln!("{o}\n(version {})", objective_version(&o)),
        None => outln!(
            "(no objective yet: nomd objective --set TEXT or --file PATH; where the project \
             wants to go; a new decision that diverges from it goes to the owner as a question)"
        ),
    }
    Ok(())
}

/// `nomd handoff`: a new one recorded, that of session `close` closed, or the
/// pending ones shown.
pub(super) fn handoff(
    store: &mut Store,
    summary: Option<String>,
    next: Option<String>,
    close: Option<i64>,
) -> Result<()> {
    match (summary, next, close) {
        (Some(summary), Some(next), _) => record(store, &summary, &next),
        (_, _, Some(id)) => {
            store.close_handoff(id)?;
            outln!("handoff of session {id} closed");
            Ok(())
        }
        _ => show_pending(store),
    }
}

/// Records a handoff. The agent of a harness's session records its session's
/// (joined before the command ran). Whoever else runs it, a person at a
/// terminal above all, is not the agent of the session open in this worktree,
/// and its handoff must not take the place of that session's (#260): it goes
/// into a session of its own.
fn record(store: &mut Store, summary: &str, next: &str) -> Result<()> {
    if store.actor().session_id.is_some() {
        let id = store.record_session(summary, next)?;
        outln!("session {id} recorded");
        return Ok(());
    }
    let ext = harness::session_from_env();
    // A session the hooks opened, of whichever harness: the variable does not
    // say which (ZCode sets Claude Code's). Not one an MCP server opened for a
    // conversation of its own (#644). DeepSeek Harness has no hooks (#656):
    // none open is its.
    let guess = match ext {
        Some(_) if !harness::in_dsh() => store.newest_open_session(None)?,
        _ => None,
    };
    if let (Some(ext), Some(open)) = (ext, guess) {
        // Run in a harness's session that is not open here (it ended, or no
        // hook opened it): the newest open session of the worktree is a guess,
        // said as one (#61).
        store.set_session(Some(open));
        let id = store.record_session(summary, next)?;
        outln!("session {id} recorded");
        eprintln!(
            "nomd: session {ext} is not open in this database: the handoff went to \
             session {id}, the newest open one in this worktree"
        );
    } else {
        let id = store.record_handoff_apart(None, summary, next)?;
        outln!(
            "session {id} recorded, a session of its own, already ended: not run by an \
             agent's open session"
        );
    }
    Ok(())
}

/// The handoffs not taken over yet, and the other sessions still open.
fn show_pending(store: &mut Store) -> Result<()> {
    // Taken before the read: a rewrite after it is not in it (#252).
    let mark = store.event_mark()?;
    let pending = store.pending_handoffs()?;
    if pending.is_empty() {
        outln!("(no pending handoff)");
    }
    for (n, s) in pending.iter().enumerate() {
        if n > 0 {
            outln!();
        }
        out!("{}", render::handoff(s));
    }
    // Those recorded since the oldest pending one, with no room
    // left at the start by them (#489): the start only names them.
    let left: Vec<String> = store
        .handoffs_crowded_out()?
        .iter()
        .map(ToString::to_string)
        .collect();
    if !left.is_empty() {
        outln!(
            "\nleft out of the start, with no room for them beside the ones above: session(s) {} \
             (the Handoff page of `nomd web` has them; closing the ones above already done, \
             `nomd handoff --close N`, makes room for the next)",
            left.join(", ")
        );
    }
    // Inside a session: recording its own takes these over.
    recorded(store.record_handoffs_read(&pending, "nomd handoff", mark))?;
    let open = store.open_sessions()?;
    if !open.is_empty() {
        outln!("\nother open sessions (no handoff yet):");
        for o in &open {
            outln!("{}", render::open_session(o, &store.draft(o.id)?));
        }
    }
    Ok(())
}

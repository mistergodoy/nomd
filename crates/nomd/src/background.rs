//! nomd in a process of its own, which whoever starts it does not wait for:
//! the summary of a session that ended without a handoff (`summary.rs`), and
//! what a session's start leaves for after it (`upkeep.rs`, #706).
//!
//! On Windows such a process would also get the hook's stdout and stderr,
//! which the harness reads to the end, and hold them until it is over: `main`
//! makes them not inheritable first (`nomd_win::std_handles_not_inherited`,
//! #335).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// nomd on the database `db`, run by `exe`, for the caller to say which
/// command: with no stdio, in the database's folder (a worktree could not be
/// removed meanwhile, on Windows), and in no session of the one that starts it
/// (`harness::without_session`): it would join that session.
pub(crate) fn nomd(exe: &Path, db: &Path) -> Command {
    let db = whole(db);
    let mut cmd = nomd_core::process::command(exe);
    cmd.arg("--db")
        .arg(&db)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::harness::without_session(&mut cmd);
    if let Some(dir) = db.parent() {
        cmd.current_dir(dir);
    }
    cmd
}

/// `path` from the root, for a process in another folder: one from `--db` or
/// `NOMD_DB` may be relative to the folder of the hook.
pub(crate) fn whole(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

/// Starts `cmd` so that it outlives the hook or the MCP server that starts it,
/// and the harness, if it is exiting. On Windows only: elsewhere it is a child
/// like any other.
#[cfg(windows)]
pub(crate) fn detach(cmd: &mut Command) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    // Out of the hook's job object when allowed, so closing it does not
    // kill the process; otherwise inside it. These flags replace the
    // `CREATE_NO_WINDOW` `process::command` may have set (#657): with
    // `DETACHED_PROCESS` it has no console, so no window, and what it starts
    // (git, the summary's `claude -p`) gets that flag from its own
    // `process::command`.
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
    if cmd.spawn().is_err() {
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        cmd.spawn()?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn detach(cmd: &mut Command) -> std::io::Result<()> {
    cmd.spawn().map(|_| ())
}

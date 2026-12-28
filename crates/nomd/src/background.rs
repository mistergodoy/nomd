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
/// and the harness, if it is exiting.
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

/// Starts `cmd` so that it outlives the hook or the MCP server that starts it,
/// and the harness, if it is exiting: in a process group of its own, which
/// neither a Ctrl-C in the terminal nor the terminal closing signals. A thread
/// waits for it, or the MCP server, which lives as long as the session, would
/// keep a zombie of each (#835); a hook that exits first leaves it to init.
/// The thread comes first: if it cannot be created (the limit of processes),
/// nothing is started, and the caller gets the error.
#[cfg(not(windows))]
pub(crate) fn detach(cmd: &mut Command) -> std::io::Result<()> {
    detach_with(cmd, std::thread::Builder::new())
}

/// [`detach`], with the thread that waits for the process made by `reaper`.
#[cfg(not(windows))]
fn detach_with(cmd: &mut Command, reaper: std::thread::Builder) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let (started, child) = std::sync::mpsc::channel::<std::process::Child>();
    reaper.name("nomd-reaper".to_owned()).spawn(move || {
        // No child comes when it could not be started: `started` is dropped.
        if let Ok(mut child) = child.recv() {
            let _ = child.wait();
        }
    })?;
    let child = cmd.process_group(0).spawn()?;
    // The thread only ends after it receives the child.
    let _ = started.send(child);
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Whether `target` (a process, or a group when negative) is there for a
    /// signal: a zombie is, until it is waited for.
    fn signalable(target: &str) -> bool {
        nomd_core::process::command("sh")
            .args(["-c", "kill -s 0 -- \"$1\"", "sh", target])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    fn until(what: &str, mut met: impl FnMut() -> bool) {
        let start = Instant::now();
        while !met() {
            assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_detached_process_leads_its_group_and_leaves_no_zombie() {
        let dir = tempfile::tempdir().unwrap();
        let (pid, go) = (dir.path().join("pid"), dir.path().join("go"));
        let mut cmd = nomd_core::process::command("sh");
        cmd.args([
            "-c",
            "echo $$ > \"$1\"; while [ ! -e \"$2\" ]; do sleep 0.05; done",
            "sh",
        ])
        .arg(&pid)
        .arg(&go)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        detach(&mut cmd).unwrap();

        let mut id = String::new();
        until("the process wrote its id", || {
            id = std::fs::read_to_string(&pid).unwrap_or_default();
            id.ends_with('\n')
        });
        let id = id.trim();
        let leads = signalable(&format!("-{id}"));
        std::fs::write(&go, "").unwrap();
        assert!(leads, "no process group {id}");
        until("the process was waited for", || !signalable(id));
    }

    #[test]
    fn without_a_thread_to_wait_for_it_no_process_starts() {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = nomd_core::process::command("sh");
        cmd.args(["-c", "echo ran > ran"])
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // A stack larger than the address space: the thread is not created.
        let reaper = std::thread::Builder::new().stack_size(1 << 60);
        detach_with(&mut cmd, reaper).unwrap_err();
        // Time for it to run, had it been started.
        std::thread::sleep(Duration::from_millis(300));
        assert!(!dir.path().join("ran").exists(), "the process started");

        detach(&mut cmd).unwrap();
        until("the process ran", || dir.path().join("ran").exists());
    }
}

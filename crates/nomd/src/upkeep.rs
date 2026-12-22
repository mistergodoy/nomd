//! What a session's start does not wait for (#706): the daily backup and
//! the slow checks of `nomd verify --quick --fix` (SQLite's own check, the
//! search index, git's worktrees and branches, the scan for secrets). They
//! took 50 to 75% of the SessionStart hook, 2 to 5 s, and Claude Code's
//! desktop app waits about 5 s for the start of a session opened with a
//! message.
//!
//! The hook starts `nomd upkeep` as a detached process once its context is
//! built ([`spawn`]), one at a time per database
//! ([`Store::take_upkeep`], [`Store::begin_upkeep`]). What it finds and cannot repair is kept in the
//! database for the next start ([`Store::upkeep_notes`]), which also says
//! when a run never ended.
//!
//! `NOMD_UPKEEP=wait`: the start runs them itself and gives what they find
//! at once, as before; the tests do, so that no process outlives them.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::Result;
use nomd_core::{Store, git};

/// Whether the start waits for them (`NOMD_UPKEEP=wait`).
pub fn waited() -> bool {
    std::env::var("NOMD_UPKEEP").is_ok_and(|v| v.trim().eq_ignore_ascii_case("wait"))
}

/// Starts them in the background on the database `db`, with git read in
/// `cwd`, unless the start waited for them or they still run. Never fails
/// the hook: a failure goes to stderr, and as a run that never ended, to
/// the next start.
pub fn spawn(store: &mut Store, db: &Path, cwd: &Path) {
    if waited() {
        return;
    }
    let started = store
        .take_upkeep()
        .map_err(anyhow::Error::from)
        .and_then(|due| {
            if due {
                crate::summary::detach(&mut command(&std::env::current_exe()?, db, cwd))?;
            }
            Ok(())
        });
    if let Err(e) = started {
        eprintln!("nomd: starting the daily backup and the slow checks: {e}");
    }
}

/// `nomd upkeep` on the database `db`, run by `exe`, with no stdio, in the
/// database's folder (not in the worktree `repo`, which could not be
/// removed meanwhile on Windows), and in no session of the one that starts
/// it (`harness::without_session`). The paths are given whole: one from
/// `--db` or `NOMD_DB` may be relative to the folder of the hook.
fn command(exe: &Path, db: &Path, repo: &Path) -> Command {
    let (db, repo) = (whole(db), whole(repo));
    let mut cmd = nomd_core::process::command(exe);
    cmd.arg("--db")
        .arg(&db)
        .arg("upkeep")
        .arg("--repo")
        .arg(repo)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::harness::without_session(&mut cmd);
    if let Some(dir) = db.parent() {
        cmd.current_dir(dir);
    }
    cmd
}

/// `path` from the root, for a process in another folder.
pub(crate) fn whole(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

/// Runs them, with git read in `repo`, unless another process does; `asked`
/// for by [`spawn`], unless another has since.
pub fn run(store: &mut Store, repo: &Path, asked: bool) -> Result<()> {
    let Some(round) = store.begin_upkeep(asked)? else {
        return Ok(());
    };
    if asked {
        crate::hook::gate("upkeep-runs", true);
    }
    let repo = git::info(repo).map(|g| g.toplevel);
    store.run_upkeep(round, repo.as_deref())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It runs in no session of the hook that starts it, as the summary.
    #[test]
    fn it_runs_in_no_session() {
        let cmd = command(Path::new("nomd"), Path::new("x/state.db"), Path::new("w"));
        crate::harness::tests::assert_removed(&cmd);
        let args: Vec<_> = cmd.get_args().collect();
        // Run in the database's folder, where a relative path would name
        // another file.
        let (db, repo) = (whole(Path::new("x/state.db")), whole(Path::new("w")));
        assert!(db.is_absolute() && repo.is_absolute());
        assert_eq!(cmd.get_current_dir(), db.parent());
        let flags = ["--db", "upkeep", "--repo"].map(std::ffi::OsStr::new);
        assert_eq!(
            args,
            [
                flags[0],
                db.as_os_str(),
                flags[1],
                flags[2],
                repo.as_os_str()
            ]
        );
    }
}

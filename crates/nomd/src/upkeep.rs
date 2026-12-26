//! What a session's start does not wait for (#706): the daily backup and
//! the slow checks of `nomd verify --quick --fix` (SQLite's own check, the
//! search index, git's worktrees and branches, the scan for secrets). They
//! took 50 to 75% of the SessionStart hook, 2 to 5 s, and Claude Code's
//! desktop app waits about 5 s for the start of a session opened with a
//! message.
//!
//! The SessionStart hook starts `nomd upkeep` as a detached process once its
//! context is built, and so does the MCP server for a session no hook opened
//! (#539) ([`spawn`]), one at a time per database ([`Store::take_upkeep`],
//! [`Store::begin_upkeep`]). What it finds and cannot repair is kept in the
//! database for the next start ([`Store::upkeep_notes`]), which also says when
//! a run never ended.
//!
//! `NOMD_UPKEEP=wait`: the start runs them itself and gives what they find
//! at once, as before; the tests do, so that no process outlives them.

use std::path::Path;
use std::process::Command;

use anyhow::Result;
use nomd_core::{Store, git};

use crate::background;

/// Whether the start waits for them (`NOMD_UPKEEP=wait`).
pub fn waited() -> bool {
    std::env::var("NOMD_UPKEEP").is_ok_and(|v| v.trim().eq_ignore_ascii_case("wait"))
}

/// Starts them in the background on the database `db`, with git read in `cwd`,
/// unless the start waited for them or they still run. Never fails the caller:
/// a failure goes to stderr, and as a run that never ended, to the next start.
pub fn spawn(store: &mut Store, db: &Path, cwd: &Path) {
    if waited() {
        return;
    }
    let started = store
        .take_upkeep()
        .map_err(anyhow::Error::from)
        .and_then(|due| {
            if due {
                background::detach(&mut command(&std::env::current_exe()?, db, cwd))?;
            }
            Ok(())
        });
    if let Err(e) = started {
        eprintln!("nomd: starting the daily backup and the slow checks: {e}");
    }
}

/// `nomd upkeep` on the database `db`, with git read in `repo`, run by `exe`
/// ([`background::nomd`]).
fn command(exe: &Path, db: &Path, repo: &Path) -> Command {
    let mut cmd = background::nomd(exe, db);
    cmd.arg("upkeep").arg("--repo").arg(background::whole(repo));
    cmd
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
        let whole = |path: &str| background::whole(Path::new(path));
        let (db, repo) = (whole("x/state.db"), whole("w"));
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

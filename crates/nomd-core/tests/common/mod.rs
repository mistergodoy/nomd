//! Shared by the integration tests of both crates (`nomd`'s take it by its
//! path): processes and git reads out of the git configuration of the
//! machine and of the git environment the tests were run with (#340), the
//! git of their fixtures (`repo.rs`), the proof that none of it comes back
//! (`callers_env.rs`), and what several ask of the store (`store.rs`).
//! `tests/git_env.rs` requires every test to go through it for the
//! processes.

// Each test binary uses its own part of it.
#![allow(dead_code, unused_imports, unused_macros)]

mod callers_env;
mod git_env;
mod repo;
mod store;

use std::ffi::OsStr;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

pub use callers_env::{
    CallersGitEnvironment, Seen, callers_git_environments, each_shows_where_it_says, make_outside,
    reaches_no_test, to_slashes,
};
pub use git_env::{NO_GIT_CONFIG, without_callers_git_env};
use nomd_core::process;
pub use repo::{
    IndexWatch, add_worktree, git, git_cmd, new_repo, repo_of_one_commit, stat_changed,
};
pub use store::{
    BUSY_WAIT, add_tag, based, compact, done, invalid, new_db, nothing, on_main, open,
    parser_and_cli, past_the_lock, pull, remove_file, remove_tag, resume, store, task, topic,
};

/// `program` (git, or the nomd binary) out of both. nomd runs a start's
/// slow checks itself (`NOMD_UPKEEP`, #706): no process outlives the test.
/// And no judge or summary runs ([`without_judges`]). The caller's
/// `CLAUDE_CONFIG_DIR` goes too: with it, nomd would look for hooks in their
/// own Claude Code settings, whatever home the test gives (#834).
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = process::command(program);
    without_callers_git_env(&mut cmd);
    without_judges(&mut cmd);
    cmd.env("NOMD_UPKEEP", "wait")
        .env_remove("CLAUDE_CONFIG_DIR");
    cmd
}

/// What picks each of nomd's judges, and the model of the summary.
pub const JUDGES: [&str; 4] = [
    "NOMD_JUDGE",
    "NOMD_KIND_JUDGE",
    "NOMD_RELEVANCE",
    "NOMD_SUMMARY",
];

/// `cmd` with every judge off and no key (#860): left to their defaults,
/// they are Jev where `TYPESAFE_API_KEY` is set and the `claude` installed
/// where it is not, and a test would call a real model and pass or fail by
/// what it says. The caller's model, address and program of each
/// (`NOMD_JUDGE_MODEL`, `_URL`, `_CMD`...) go too. A test that wants a
/// judge, or the default, says so after it.
fn without_judges(cmd: &mut Command) {
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if JUDGES.iter().any(|judge| name.starts_with(judge)) {
            cmd.env_remove(key);
        }
    }
    cmd.envs(JUDGES.map(|judge| (judge, "off")))
        .env_remove("TYPESAFE_API_KEY");
}

/// nomd's folder of the user (`NOMD_STATE_DIR`, #449), one per test (its
/// thread, gone with it): the databases each session works in are noted
/// there, and tests running at the same time with the same session ids
/// would mark each other's databases at a compaction. Nor do the tests
/// write in the user's own.
pub fn state_dir() -> PathBuf {
    thread_local! {
        static DIR: tempfile::TempDir = tempfile::tempdir().unwrap();
    }
    DIR.with(|d| d.path().to_owned())
}

/// The source of the test binary `name`: its file in the `tests` of the
/// package that runs, and the parts in the folder of the same name.
pub fn source_of(name: &str) -> String {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let parts = std::fs::read_dir(tests.join(name)).unwrap();
    std::iter::once(tests.join(format!("{name}.rs")))
        .chain(parts.map(|part| part.unwrap().path()))
        .map(|file| std::fs::read_to_string(file).unwrap())
        .collect()
}

/// `text` as the `>` of Windows PowerShell 5.1 writes it: UTF-16, little
/// endian, with its byte order mark.
pub fn utf16(text: &str) -> Vec<u8> {
    std::iter::once(0xFEFF)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Writes `input` to the piped stdin of `child` and closes it. A command
/// that does not read it (a line it refuses) may be gone already, and the
/// write fails with `BrokenPipe` (#801): what the command did is for the
/// test to check. Any other failure is the test's.
pub fn feed(child: &mut Child, input: &str) {
    let written = child.stdin.take().unwrap().write_all(input.as_bytes());
    if let Err(e) = written {
        assert_eq!(e.kind(), ErrorKind::BrokenPipe, "writing the stdin: {e}");
    }
}

/// Set in the child that `runs_without_git_config` runs a test in.
pub const CHILD_WITHOUT_GIT_CONFIG: &str = "NOMD_TEST_CHILD_WITHOUT_GIT_CONFIG";

/// Whether the test `name` runs in this process: one without the machine's
/// git configuration nor the git environment the tests were run with,
/// nomd's reads included. They inherit this process's environment, which a
/// test does not change (`set_var` is unsafe, and the workspace forbids
/// it), and the machine's configuration would reach them: with
/// `core.fsmonitor` on, the first read starts git's daemon, which creates
/// `.git/fsmonitor--daemon` (#420); and so would a `GIT_DIR` or a
/// `GIT_INDEX_FILE`. Out of such a process, it runs the test again in a
/// child of this binary out of both, requires it passed, and says no.
/// Every test that reads git with nomd in its own process starts with
/// `out_of_git_env!`, which finds the name.
pub fn runs_without_git_config(name: &str) -> bool {
    if std::env::var_os(CHILD_WITHOUT_GIT_CONFIG).is_some() {
        return true;
    }
    let child = command(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture"])
        .env(CHILD_WITHOUT_GIT_CONFIG, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("test result: ok. 1 passed"),
        "{name}, run without the machine's git configuration:\n{stdout}\n{}",
        String::from_utf8_lossy(&child.stderr)
    );
    false
}

/// First in a test that reads git with nomd in its own process: the test
/// goes on only in a child out of the machine's git configuration and the
/// caller's git environment ([`runs_without_git_config`]). The name is
/// taken from the function it is in, so it cannot go stale.
macro_rules! out_of_git_env {
    () => {
        fn here() {}
        let name = std::any::type_name_of_val(&here);
        let name = name.strip_suffix("::here").unwrap();
        // Without the crate's name, as libtest gives it.
        let name = name.split_once("::").unwrap().1;
        if !$crate::common::runs_without_git_config(name) {
            return;
        }
    };
}
pub(crate) use out_of_git_env;

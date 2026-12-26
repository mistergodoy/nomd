//! Branches: the writes made on one, what the review of the repository says of
//! it, and what its discard puts back.

mod common;

#[path = "branch/claims.rs"]
mod claims;
#[path = "branch/discard.rs"]
mod discard;
#[path = "branch/relations.rs"]
mod relations;
#[path = "branch/repository.rs"]
mod repository;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use common::done;
use nomd_core::branch::Verdict;
use nomd_core::{Actor, ItemPatch, Kind, LinkKind, NewItem, Status, Store, process};

fn store() -> Store {
    common::based(common::on_main())
}

fn on(s: &mut Store, branch: &str) {
    s.set_location(Some(branch.into()), Some(format!("/wt/{branch}")));
}

fn task(s: &mut Store, kind: Kind, title: &str) -> i64 {
    s.create_item(NewItem::new(kind, title)).unwrap()
}

/// How long a test that runs git or opens a database file may take (#542):
/// seconds alone, over a minute on a machine at 100% of CPU. Only a test
/// that will not end reaches it.
const LIMIT: Duration = Duration::from_secs(15 * 60);

/// The last git command each running test asked for, by the test's name.
static LAST_GIT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The running test's name: libtest gives it to the test's thread (with
/// `--test-threads=1` that is the main thread, `main`).
fn test_name() -> String {
    std::thread::current().name().unwrap_or("?").to_owned()
}

fn note_git(args: &[&str]) {
    LAST_GIT
        .lock()
        .unwrap()
        .insert(test_name(), format!("git {}", args.join(" ")));
}

/// #542: this binary once ran for two hours with nothing saying where it
/// was. While what this returns lives, the test has `limit` to end; past
/// it, the binary exits with 101, saying which test and the last git
/// command it asked for. The whole binary: nothing ends a thread that
/// waits (on a git, a lock, a pipe). A git left waiting is not ended, so it
/// can still be looked at. Not covered: libtest itself waiting
/// to print a result to a stdout no one reads, after the test ended.
fn time_limit(limit: Duration) -> mpsc::Sender<()> {
    let (running, ended) = mpsc::channel();
    let test = test_name();
    std::thread::spawn(move || {
        // The sender dropped (the test ended, or panicked) is Disconnected.
        if ended.recv_timeout(limit) != Err(mpsc::RecvTimeoutError::Timeout) {
            return;
        }
        // Written apart: with stderr in a pipe no one reads, the write
        // would wait too. Not eprintln!, which libtest captures.
        let (said, wait) = mpsc::channel();
        std::thread::spawn(move || {
            let last = LAST_GIT
                .try_lock()
                .ok()
                .and_then(|l| l.get(&test).cloned())
                .unwrap_or_else(|| "none".into());
            let _ = writeln!(
                std::io::stderr(),
                "test {test} did not end in {limit:?} (#542); last git command: {last}"
            );
            let _ = said.send(());
        });
        let _ = wait.recv_timeout(Duration::from_secs(5));
        std::process::exit(101);
    });
    running
}

/// #542: a test that does not end takes the binary down at its limit, and
/// the output says which one and its last git command. Run again in a
/// child, where it waits for longer than the limit it gets.
#[test]
fn a_test_that_does_not_end_is_named_at_its_limit() {
    common::out_of_git_env!();
    const HANG: &str = "NOMD_TEST_BRANCH_HANG";
    const NAME: &str = "a_test_that_does_not_end_is_named_at_its_limit";
    if std::env::var_os(HANG).is_some() {
        let _limit = time_limit(Duration::from_millis(100));
        note_git(&["status", "-q"]);
        std::thread::sleep(Duration::from_secs(120));
        return;
    }
    let out = process::command(std::env::current_exe().unwrap())
        .args([NAME, "--exact", "--test-threads=2"])
        .env(HANG, "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(101), "{stderr}");
    assert!(
        stderr.contains(&format!("test {NAME} did not end"))
            && stderr.contains("last git command: git status -q"),
        "{stderr}"
    );
}

fn links(s: &Store) -> i64 {
    s.connection()
        .query_row("SELECT count(*) FROM links", [], |r| r.get(0))
        .unwrap()
}

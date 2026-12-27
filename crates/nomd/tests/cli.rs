//! The commands of `nomd` as a person or an agent runs them in a shell: what
//! each prints, writes and refuses, and its exit code.

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;
#[path = "common/fake_api.rs"]
mod fake_api;

#[path = "cli/items.rs"]
mod items;
#[path = "cli/judges.rs"]
mod judges;
#[path = "cli/objective.rs"]
mod objective;
#[path = "cli/project.rs"]
mod project;
#[path = "cli/review.rs"]
mod review;
#[path = "cli/watch.rs"]
mod watch;

use std::path::{Path, PathBuf};
use std::process::Output;

use fake_api::{listen, serve_always, serve_once};

fn nomd(dir: &Path, db: &Path, args: &[&str]) -> Output {
    common::command(env!("CARGO_BIN_EXE_nomd"))
        // Not the developer's own settings, where `init` looks for hooks (#886).
        .env("CLAUDE_CONFIG_DIR", common::state_dir())
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .args(args)
        .current_dir(dir)
        .env("NOMD_DB", db)
        .output()
        .unwrap()
}

/// As [`nomd`], with Jev as the judge: the server at `url` answers for it.
fn nomd_with_jev(dir: &Path, db: &Path, url: &str, args: &[&str]) -> Output {
    common::command(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "jev")
        .env("NOMD_KIND_JUDGE_URL", url)
        .env("TYPESAFE_API_KEY", "test-key")
        .args(args)
        .current_dir(dir)
        .env("NOMD_DB", db)
        .output()
        .unwrap()
}

fn ok(dir: &Path, db: &Path, args: &[&str]) -> String {
    let out = nomd(dir, db, args);
    assert!(
        out.status.success(),
        "nomd {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// Adds `net`, the first topic of the project.
fn add_net(dir: &Path, db: &Path) {
    let what = "Networking: uploads, retries, HTTP errors and timeouts.";
    ok(dir, db, &["topic", "add", "net", what, "--seen", "1"]);
}

/// A folder with a new database in it, made by `nomd init`, and its path.
fn new_project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    ok(dir.path(), &db, &["init"]);
    (dir, db)
}

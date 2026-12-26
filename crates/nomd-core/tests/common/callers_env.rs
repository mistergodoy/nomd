//! The proof that the git environment of whoever runs the tests reaches no
//! git of theirs (#420, from its reviews): the environments `cargo test` can
//! come with that would reach one, each seen as soon as it does.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Stdio;

use nomd_core::process;

use super::CHILD_WITHOUT_GIT_CONFIG;
use super::repo::{git, git_cmd, new_repo};

/// Where a git environment of whoever runs the tests shows when a git
/// command, or a nomd, runs with it ([`callers_git_environments`]).
pub enum Seen {
    /// The git command fails.
    Fails,
    /// Something is written in the folder outside, under that name.
    Writes(&'static str),
}

/// A git environment of whoever runs the tests
/// ([`callers_git_environments`]).
pub struct CallersGitEnvironment<'a> {
    pub env: Vec<(&'static str, String)>,
    /// The tests that run in it.
    pub tests: &'a [&'a str],
    pub seen: Seen,
}

/// The folder outside: what [`callers_git_environments`] points at, made
/// before the tests run. `index`, a file that is no index, and
/// `fsmonitor-count.sh` and `fsmonitor-parameters.sh`, hooks for
/// `core.fsmonitor` that, run, write `fsmonitor-count-ran` and
/// `fsmonitor-parameters-ran`. It has a space and a `'` in its name, which
/// every path to it in a configuration the shell reads has to survive
/// ([`sq`]).
pub fn make_outside() -> tempfile::TempDir {
    let outside = tempfile::Builder::new()
        .prefix("nomd's outside ")
        .tempdir()
        .unwrap();
    let o = outside.path();
    std::fs::write(o.join("index"), "no index\n").unwrap();
    for by in ["count", "parameters"] {
        let hook = o.join(format!("fsmonitor-{by}.sh"));
        let ran = sq(&to_slashes(&o.join(format!("fsmonitor-{by}-ran"))));
        std::fs::write(&hook, format!("#!/bin/sh\necho \"$@\" >> {ran}\nexit 1\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    outside
}

/// `path` with `/` for `\`: git runs a `core.fsmonitor` hook through the
/// shell, which takes a `\` as an escape.
pub fn to_slashes(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

/// `s` in single quotes, each `'` in it as `'\''`: one word for the shell
/// that runs a `core.fsmonitor` hook (the path of the hook as it is, or a
/// space in it splits it, and git, the hook failed, reads as if there were
/// none: #420, from its fourth review), and the quoting
/// `GIT_CONFIG_PARAMETERS` reads.
fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The git environments `cargo test` can come with that would reach a test
/// (#420, from its second and third reviews), each pointing out of the
/// test's repository, into `outside` ([`make_outside`]), and each seen by
/// `outside` or by the test as soon as one git command runs with it, the
/// fixture's or one of nomd's reads: `GIT_DIR` at a repository not there
/// (`git init` would make it, any other command fails); `GIT_INDEX_FILE` at
/// `index`, a file that is no index (every command that reads it fails);
/// `core.ignoreStat` (which `git add` and `git commit` would follow) with
/// `core.fsmonitor` at a hook that writes in `outside` (which `git status`
/// and `git diff-index` would run), by `GIT_CONFIG_COUNT` and by
/// `GIT_CONFIG_PARAMETERS`, each its own hook, its path quoted ([`sq`]); and
/// `GIT_TRACE`, which every git command writes to (`trace`), whatever it
/// reads. `GIT_TRACE` comes with the tests of `every`, and would be seen in
/// any of them; the others, to keep the load down, with the ones of
/// `worktree`, whose git commands write and read the worktree and the
/// index, where each would be seen on its own.
pub fn callers_git_environments<'a>(
    outside: &Path,
    worktree: &'a [&'a str],
    every: &'a [&'a str],
) -> Vec<CallersGitEnvironment<'a>> {
    let at = |name: &str| to_slashes(&outside.join(name));
    let fsmonitor = |by: &str| sq(&at(&format!("fsmonitor-{by}.sh")));
    let probe = |env, tests, seen| CallersGitEnvironment { env, tests, seen };
    vec![
        probe(vec![("GIT_DIR", at("repo.git"))], worktree, Seen::Fails),
        probe(vec![("GIT_INDEX_FILE", at("index"))], worktree, Seen::Fails),
        probe(
            vec![
                ("GIT_CONFIG_COUNT", "2".to_owned()),
                ("GIT_CONFIG_KEY_0", "core.ignoreStat".to_owned()),
                ("GIT_CONFIG_VALUE_0", "true".to_owned()),
                ("GIT_CONFIG_KEY_1", "core.fsmonitor".to_owned()),
                ("GIT_CONFIG_VALUE_1", fsmonitor("count")),
            ],
            worktree,
            Seen::Writes("fsmonitor-count-ran"),
        ),
        probe(
            vec![(
                "GIT_CONFIG_PARAMETERS",
                format!(
                    "{} {}",
                    sq("core.ignoreStat=true"),
                    sq(&format!("core.fsmonitor={}", fsmonitor("parameters")))
                ),
            )],
            worktree,
            Seen::Writes("fsmonitor-parameters-ran"),
        ),
        probe(
            vec![("GIT_TRACE", at("trace"))],
            every,
            Seen::Writes("trace"),
        ),
    ]
}

/// Every file and folder under `dir`, each file with its bytes.
fn everything_under(dir: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let name = to_slashes(path.strip_prefix(dir).unwrap());
            if path.is_dir() {
                found.insert(name, None);
                folders.push(path);
            } else {
                found.insert(name, Some(std::fs::read(&path).unwrap()));
            }
        }
    }
    found
}

/// What changed under `dir` since `before` ([`everything_under`]).
fn changed_since(before: &BTreeMap<String, Option<Vec<u8>>>, dir: &Path) -> BTreeSet<String> {
    let after = everything_under(dir);
    after
        .keys()
        .chain(before.keys())
        .filter(|name| after.get(*name) != before.get(*name))
        .cloned()
        .collect()
}

/// Each of `probes` set in a child of this test binary that runs its tests,
/// with `args` too, all the children at once: every one passes, and nothing
/// in `outside` changed, nothing made there.
pub fn reaches_no_test(outside: &Path, probes: &[CallersGitEnvironment<'_>], args: &[&str]) {
    let before = everything_under(outside);
    let children: Vec<_> = probes
        .iter()
        .map(|probe| {
            let child = process::command(std::env::current_exe().unwrap())
                .args(probe.tests)
                .args(["--exact", "--nocapture"])
                .args(args)
                .env_remove(CHILD_WITHOUT_GIT_CONFIG)
                .envs(probe.env.iter().map(|(k, v)| (k, v)))
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            (probe, child)
        })
        .collect();
    let mut failed = String::new();
    for (probe, child) in children {
        let child = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        let passed = format!("test result: ok. {} passed", probe.tests.len());
        if !(child.status.success() && stdout.contains(&passed)) {
            let stderr = String::from_utf8_lossy(&child.stderr);
            failed += &format!("\n== with {:?}:\n{stdout}\n{stderr}", probe.env);
        }
    }
    let changed = changed_since(&before, outside);
    assert!(
        failed.is_empty() && changed.is_empty(),
        "changed out of the tests: {changed:?}{failed}"
    );
}

/// The positive control of [`reaches_no_test`] (#420, from its fourth
/// review): without the isolation, each of `probes` fires, so nothing seen
/// there is nothing there. Its environment given back to the `git status`
/// nomd runs ([`git_cmd`], which takes it off, then the environment), in a
/// repository with a commit and a file changed since, and to what `also`
/// runs in it, shows where it says ([`Seen`]): with a hook of
/// `core.fsmonitor`, its file written, which a path the shell splits (a
/// space in `outside`) would not write, the status passing all the same.
pub fn each_shows_where_it_says(
    outside: &Path,
    probes: &[CallersGitEnvironment<'_>],
    also: impl Fn(&Path, &CallersGitEnvironment<'_>),
) {
    let repo = tempfile::tempdir().unwrap();
    let r = repo.path();
    new_repo(r, "main");
    std::fs::write(r.join("a.txt"), "a\n").unwrap();
    git(r, &["add", "-A"]);
    git(r, &["commit", "-qm", "init"]);
    std::fs::write(r.join("a.txt"), "b\n").unwrap();
    for probe in probes {
        let before = everything_under(outside);
        let status = git_cmd()
            .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
            .env("GIT_OPTIONAL_LOCKS", "0")
            .envs(probe.env.iter().map(|(k, v)| (k, v)))
            .current_dir(r)
            .output()
            .unwrap();
        also(r, probe);
        let changed = changed_since(&before, outside);
        let shown = match probe.seen {
            Seen::Fails => !status.status.success(),
            Seen::Writes(name) => changed.iter().any(|c| c.starts_with(name)),
        };
        assert!(
            shown,
            "{:?}, given to a git, did not show (changed: {changed:?}): the probe sees nothing\n{}",
            probe.env,
            String::from_utf8_lossy(&status.stderr)
        );
    }
}

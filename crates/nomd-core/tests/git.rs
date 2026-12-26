mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{CHILD_WITHOUT_GIT_CONFIG, runs_without_git_config, without_callers_git_env};
use nomd_core::{git, location, process};

/// A git command for a test's own use: its fixture and its checks.
fn git_cmd() -> Command {
    common::command("git")
}

fn sh(dir: &Path, args: &[&str]) {
    let ok = git_cmd()
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn changed_files_keep_their_full_path() {
    if !runs_without_git_config("changed_files_keep_their_full_path") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    sh(d, &["init", "-q", "-b", "main"]);
    sh(d, &["config", "user.name", "t"]);
    sh(d, &["config", "user.email", "t@example.invalid"]);
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src/parser.rs"), "a\n").unwrap();
    std::fs::write(d.join("old.rs"), "b\n").unwrap();
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "init"]);
    assert!(git::changed_files(d).is_empty());
    assert!(git::head_commit(d).is_some());

    // Unstaged change first: porcelain starts that line with a space.
    std::fs::write(d.join("src/parser.rs"), "changed\n").unwrap();
    sh(d, &["mv", "old.rs", "new.rs"]);
    std::fs::create_dir_all(d.join("docs")).unwrap();
    std::fs::write(d.join("docs/notes.txt"), "c\n").unwrap();

    let mut files = git::changed_files(d);
    files.sort();
    assert_eq!(files, ["docs/notes.txt", "new.rs", "src/parser.rs"]);
}

/// #267: a path out of ASCII comes as it is from changed_files,
/// unpushed_files and file_moved_to, never quoted with its bytes in octal, as
/// git writes it without `-z` while `core.quotepath` is on (its default,
/// set in the repository so the machine's configuration does not hide it).
#[test]
fn accented_paths_come_as_they_are() {
    if !runs_without_git_config("accented_paths_come_as_they_are") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    sh(d, &["init", "-q", "-b", "main"]);
    sh(d, &["config", "user.name", "t"]);
    sh(d, &["config", "user.email", "t@example.invalid"]);
    sh(d, &["config", "core.quotepath", "true"]);
    std::fs::create_dir_all(d.join("docs")).unwrap();
    std::fs::write(d.join("docs/decisão.md"), "a\n").unwrap();
    std::fs::write(d.join("docs/índice.md"), "b\n").unwrap();
    std::fs::write(d.join("docs/velho.md"), "c\n").unwrap();
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "init"]);
    // The commits past `base` are the ones not pushed.
    sh(d, &["branch", "-q", "base"]);
    sh(d, &["branch", "-q", "--set-upstream-to=base"]);
    assert!(git::unpushed_files(d).is_empty());

    // Modified, untracked, and renamed by git mv (staged).
    std::fs::write(d.join("docs/decisão.md"), "changed\n").unwrap();
    std::fs::write(d.join("docs/ação nova.md"), "d\n").unwrap();
    sh(d, &["mv", "docs/índice.md", "docs/sumário.md"]);
    let mut files = git::changed_files(d);
    files.sort();
    assert_eq!(
        files,
        ["docs/ação nova.md", "docs/decisão.md", "docs/sumário.md"]
    );
    assert_eq!(
        git::file_moved_to(d, "docs/índice.md").as_deref(),
        Some("docs/sumário.md")
    );

    // Committed: not pushed yet, and the rename found in the log.
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "two"]);
    sh(d, &["mv", "docs/velho.md", "docs/ação.md"]);
    sh(d, &["commit", "-qm", "three"]);
    assert!(git::changed_files(d).is_empty());
    assert_eq!(
        git::unpushed_files(d),
        [
            "docs/ação nova.md",
            "docs/ação.md",
            "docs/decisão.md",
            "docs/sumário.md"
        ]
    );
    assert_eq!(
        git::file_moved_to(d, "docs/índice.md").as_deref(),
        Some("docs/sumário.md")
    );
    assert_eq!(
        git::file_moved_to(d, "docs/velho.md").as_deref(),
        Some("docs/ação.md")
    );
    assert_eq!(git::file_moved_to(d, "docs/decisão.md"), None);
}

fn out(dir: &Path, args: &[&str]) -> String {
    let out = git_cmd().args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Commits the index with a signature no one can check: with
/// `log.showSignature` on, git writes "No signature" (without
/// `gpg.ssh.allowedSignersFile`) before it in each log, without running
/// any signing program.
fn signed_commit(d: &Path, message: &str) -> String {
    use std::io::Write as _;
    let tree = out(d, &["write-tree"]);
    let parent = out(d, &["rev-parse", "HEAD"]);
    let object = format!(
        "tree {tree}\nparent {parent}\n\
         author t <t@example.invalid> 1700000000 +0000\n\
         committer t <t@example.invalid> 1700000000 +0000\n\
         gpgsig -----BEGIN SSH SIGNATURE-----\n Zm9v\n -----END SSH SIGNATURE-----\n\
         \n{message}\n"
    );
    let mut child = git_cmd()
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .current_dir(d)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(object.as_bytes())
        .unwrap();
    let written = child.wait_with_output().unwrap();
    assert!(written.status.success());
    let commit = String::from_utf8(written.stdout).unwrap().trim().to_owned();
    let reason = format!("commit: {message}");
    sh(d, &["update-ref", "-m", &reason, "HEAD", &commit]);
    commit
}

/// #342: what git prints for a log follows the user's configuration; the
/// calls whose output nomd reads set theirs. Otherwise, with
/// `log.abbrevCommit` or `format.pretty`, `git patch-id` would not find the
/// squash's commit (all zeros); with `log.showSignature`, a line about each
/// signed commit would come among the reflog's entries, the paths and the
/// commits; with `log.follow`, the log that finds a committed rename fails.
#[test]
fn the_users_log_configuration_does_not_change_what_is_read() {
    if !runs_without_git_config("the_users_log_configuration_does_not_change_what_is_read") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    sh(d, &["init", "-q", "-b", "main"]);
    sh(d, &["config", "user.name", "t"]);
    sh(d, &["config", "user.email", "t@example.invalid"]);
    for (key, value) in [
        ("log.abbrevCommit", "true"),
        ("format.pretty", "format:%h %s"),
        ("log.showSignature", "true"),
        ("log.follow", "true"),
        ("log.decorate", "full"),
    ] {
        sh(d, &["config", key, value]);
    }
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    std::fs::write(d.join("old.rs"), "fn main() {\n    println!(\"old\");\n}\n").unwrap();
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "init"]);
    let start = out(d, &["rev-parse", "HEAD"]);
    // The commits past `base` are the ones not pushed.
    sh(d, &["branch", "-q", "base"]);
    sh(d, &["branch", "-q", "--set-upstream-to=base"]);

    // Two signed commits on feat, then squashed into main, signed too.
    sh(d, &["switch", "-q", "-c", "feat"]);
    sh(d, &["mv", "old.rs", "new.rs"]);
    std::fs::write(d.join("b.txt"), "b\n").unwrap();
    sh(d, &["add", "-A"]);
    signed_commit(d, "one");
    std::fs::write(d.join("c.txt"), "c\n").unwrap();
    sh(d, &["add", "-A"]);
    let tip = signed_commit(d, "two");
    sh(d, &["switch", "-q", "main"]);
    sh(d, &["merge", "-q", "--squash", "feat"]);
    let squash = signed_commit(d, "feat squashed");

    assert_eq!(
        git::landed_in(d, Some("feat"), &start, &tip, "main"),
        Some(squash.clone())
    );
    let left: Vec<String> = git::left_commits(d, "feat")
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    assert_eq!(left, [tip]);
    assert_eq!(git::unpushed_files(d), ["b.txt", "c.txt", "new.rs"]);
    assert_eq!(git::file_moved_to(d, "old.rs").as_deref(), Some("new.rs"));
    let moves = git::head_moves(d, &start, &squash, 5);
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert!(
        moves[0].starts_with(&squash[..7]) && moves[0].ends_with(" feat squashed"),
        "{moves:?}"
    );
}

/// 2001: a time no file of a repository made by a test has.
fn in_2001() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000)
}

/// Takes the modification time of `path` back to 2001: its stat no longer
/// matches the index, so the next refresh of the index rewrites it.
fn stat_changed(path: &Path) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(in_2001())
        .unwrap();
}

/// Takes the modification time of the directory `dir` back to 2001, and
/// gives it as the filesystem keeps it. A file created or removed in it
/// moves it again: `.git/index.lock` taken and let go moves the one of
/// `.git` even when git writes nothing (#420).
fn dir_back_to_2001(dir: &Path) -> std::time::SystemTime {
    #[cfg(windows)]
    let handle = {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_WRITE_ATTRIBUTES, to set its times; FILE_FLAG_BACKUP_SEMANTICS,
        // without which Windows opens no directory.
        std::fs::File::options()
            .access_mode(0x100)
            .custom_flags(0x0200_0000)
            .open(dir)
    };
    #[cfg(not(windows))]
    let handle = std::fs::File::open(dir);
    handle.unwrap().set_modified(in_2001()).unwrap();
    modified(dir)
}

fn modified(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

/// Puts the modification time of the index `index` a day ahead, and gives
/// it as the filesystem keeps it. No file is then as new as the index, so
/// none of its entries is "racy", which makes `git status` with the locks
/// write it again with the same bytes (2.43, 2.52 and 2.55 do, with the
/// index no newer than a file); and an index written again, `index.lock`
/// renamed over it, has the time of the write.
fn index_ahead(index: &Path) -> std::time::SystemTime {
    let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(86_400);
    std::fs::File::options()
        .write(true)
        .open(index)
        .unwrap()
        .set_modified(ahead)
        .unwrap();
    modified(index)
}

/// #420: reading git never takes `.git/index.lock`, so a `git add` or a
/// `git commit` running beside a hook never finds it taken. With a file
/// whose stat no longer matches the index, `git status` refreshes the
/// index and writes it back under the lock unless optional locks are off
/// (`changed_files`), and `git diff HEAD` writes it even then
/// (`file_moved_to`, which reads with `git diff-index`). A lock taken and let
/// go with nothing written leaves the index as it was, but moves the
/// modification time of `.git`, where git creates and removes it. The two
/// `git status` at the end, with the locks, show the test sees both: the
/// first writes the index; the second, with nothing left to refresh and
/// the index newer than every file (`index_ahead`), only takes the lock,
/// as the modification time of the index, which does not move, shows.
#[test]
fn reading_git_never_takes_the_index_lock() {
    if !runs_without_git_config("reading_git_never_takes_the_index_lock") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    sh(d, &["init", "-q", "-b", "main"]);
    sh(d, &["config", "user.name", "t"]);
    sh(d, &["config", "user.email", "t@example.invalid"]);
    sh(d, &["config", "core.autocrlf", "false"]);
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    let lines: String = (1..=50).map(|n| format!("line {n}\n")).collect();
    std::fs::write(d.join("old.txt"), &lines).unwrap();
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "init"]);
    // Renamed by git mv, then changed: only the rename detection of a
    // diff against the worktree finds where it went.
    sh(d, &["mv", "old.txt", "new.txt"]);
    std::fs::write(d.join("new.txt"), format!("{lines}one more\n")).unwrap();
    stat_changed(&d.join("a.txt"));
    let index = || std::fs::read(d.join(".git/index")).unwrap();
    let before = index();
    let git_dir = d.join(".git");
    let at = dir_back_to_2001(&git_dir);
    let untouched = |what: &str| {
        assert!(index() == before, "{what} wrote the index");
        assert!(
            modified(&git_dir) == at,
            "{what} created or removed a file in .git: took .git/index.lock"
        );
    };

    assert_eq!(git::file_moved_to(d, "old.txt").as_deref(), Some("new.txt"));
    untouched("file_moved_to");
    // a.txt has its content: not changed.
    assert_eq!(git::changed_files(d), ["new.txt"]);
    untouched("changed_files");
    assert!(git::info(d).is_some());
    assert!(git::head_and_branch(d).is_some());
    assert_eq!(git::list_files(d).unwrap().unwrap(), ["a.txt", "new.txt"]);
    assert!(git::unpushed_files(d).is_empty());
    assert_eq!(git::worktrees(d).len(), 1);
    let head = git::head_commit(d).unwrap();
    assert!(git::is_ancestor(d, &head, &head));
    assert_eq!(git::head_moves(d, &head, &head, 5).len(), 1);
    assert_eq!(git::merge_base(d, "HEAD", "main"), Some(head));
    assert_eq!(git::local_branches(d), ["main"]);
    assert!(git::branch_renames(d).is_empty());
    assert!(git::amended_from(d).is_empty());
    assert_eq!(git::default_branch(d).as_deref(), Some("main"));
    untouched("a read");

    let locked_status = || {
        let status = git_cmd()
            .args(["status", "--porcelain"])
            .env_remove("GIT_OPTIONAL_LOCKS")
            .current_dir(d)
            .output()
            .unwrap();
        assert!(status.status.success());
    };
    locked_status();
    assert!(
        index() != before,
        "git status with its locks did not write the index: nothing above was tested"
    );
    let index_at = index_ahead(&git_dir.join("index"));
    let at = dir_back_to_2001(&git_dir);
    locked_status();
    assert!(
        modified(&git_dir.join("index")) == index_at,
        "the second git status wrote the index: .git moved by that write, not only the lock"
    );
    assert!(
        modified(&git_dir) != at,
        "a lock taken and let go did not move .git: nothing above was tested"
    );
}

/// #420, from its review: `file_moved_to` compares HEAD with the worktree
/// (`git diff-index` without `--cached`, as `git diff HEAD` did before),
/// not with the index alone. Two renames only the worktree holds: a file
/// moved without git, its new name staged and the removal of the old one
/// not (`git add new`); and one whose new name is only intended (`git add
/// -N`). In the index, the old names are still there and the intended one
/// is empty: neither is a rename, as the diff of the index at the end
/// shows.
#[test]
fn file_moved_to_finds_a_rename_only_the_worktree_holds() {
    if !runs_without_git_config("file_moved_to_finds_a_rename_only_the_worktree_holds") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    sh(d, &["init", "-q", "-b", "main"]);
    sh(d, &["config", "user.name", "t"]);
    sh(d, &["config", "user.email", "t@example.invalid"]);
    sh(d, &["config", "core.autocrlf", "false"]);
    let lines = |word: &str| -> String { (1..=50).map(|n| format!("{word} {n}\n")).collect() };
    std::fs::write(d.join("old.txt"), lines("line")).unwrap();
    std::fs::write(d.join("two.txt"), lines("row")).unwrap();
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "init"]);
    std::fs::rename(d.join("old.txt"), d.join("new.txt")).unwrap();
    sh(d, &["add", "new.txt"]);
    std::fs::rename(d.join("two.txt"), d.join("three.txt")).unwrap();
    sh(d, &["add", "-N", "three.txt"]);

    assert_eq!(git::file_moved_to(d, "old.txt").as_deref(), Some("new.txt"));
    assert_eq!(
        git::file_moved_to(d, "two.txt").as_deref(),
        Some("three.txt")
    );

    let cached = git_cmd()
        .args(["diff-index", "--cached", "-M", "--name-status", "HEAD"])
        .current_dir(d)
        .output()
        .unwrap();
    assert!(cached.status.success());
    let cached = String::from_utf8(cached.stdout).unwrap();
    assert!(
        !cached.lines().any(|l| l.starts_with('R')),
        "the index holds a rename: nothing above was tested\n{cached}"
    );
}

/// What `callers_git_environments` points at, made before the tests run
/// (#420, from its second and third reviews): `index`, a file that is no
/// index, and `fsmonitor-count.sh` and `fsmonitor-parameters.sh`, hooks
/// for `core.fsmonitor` that, run, write `fsmonitor-count-ran` and
/// `fsmonitor-parameters-ran`.
fn make_outside(outside: &Path) {
    std::fs::write(outside.join("index"), "no index\n").unwrap();
    for by in ["count", "parameters"] {
        let hook = outside.join(format!("fsmonitor-{by}.sh"));
        let ran = sq(&to_slashes(&outside.join(format!("fsmonitor-{by}-ran"))));
        std::fs::write(&hook, format!("#!/bin/sh\necho \"$@\" >> {ran}\nexit 1\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

/// `path` with `/` for `\`: git runs a `core.fsmonitor` hook through the
/// shell, which takes a `\` as an escape.
fn to_slashes(path: &Path) -> String {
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

/// Where a git environment of whoever runs the tests shows when a git
/// command runs with it (`callers_git_environments`).
enum Seen {
    /// The command fails.
    Fails,
    /// The command writes in `outside`, in the file or folder of that name.
    Writes(&'static str),
}

/// A git environment of whoever runs the tests
/// (`callers_git_environments`).
struct CallersGitEnvironment {
    env: Vec<(&'static str, String)>,
    /// The tests of this file that run in it; `None`, every other one.
    tests: Option<&'static [&'static str]>,
    seen: Seen,
}

/// The git environments `cargo test` can come with that would reach a
/// test (#420, from its second and third reviews), each pointing out of
/// the test's repository, into `outside` (`make_outside`), and each seen
/// by `outside` or by the test as soon as one git command runs with it,
/// the fixture's or one of nomd's reads: `GIT_DIR` at a repository not
/// there (`git init` would make it, any other command fails);
/// `GIT_INDEX_FILE` at `index`, a file that is no index (every command
/// that reads it fails); `core.ignoreStat` (which `git add` and `git
/// commit` would follow) with `core.fsmonitor` at a hook that writes in
/// `outside` (which `git status` and `git diff-index` would run), by
/// `GIT_CONFIG_COUNT` and by `GIT_CONFIG_PARAMETERS`, each its own hook,
/// its path quoted (`sq`); and `GIT_TRACE`, which every git command
/// writes to (`trace`), whatever it reads. `GIT_TRACE` comes with every
/// test of this file, and would be seen in any of them; the others, to
/// keep the load down, with the ones whose git commands write and read the
/// worktree and the index (`READS_THE_WORKTREE`), where each would be seen
/// on its own.
fn callers_git_environments(outside: &Path) -> [CallersGitEnvironment; 5] {
    let at = |name: &str| to_slashes(&outside.join(name));
    let fsmonitor = |by: &str| sq(&at(&format!("fsmonitor-{by}.sh")));
    let probe = |env, tests, seen| CallersGitEnvironment { env, tests, seen };
    let worktree = Some(&READS_THE_WORKTREE[..]);
    [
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
            None,
            Seen::Writes("trace"),
        ),
    ]
}

/// What changed in `outside` from `before` to `after` (`everything_under`).
fn changes(
    before: &std::collections::BTreeMap<String, Option<Vec<u8>>>,
    after: &std::collections::BTreeMap<String, Option<Vec<u8>>>,
) -> std::collections::BTreeSet<String> {
    after
        .keys()
        .chain(before.keys())
        .filter(|name| after.get(*name) != before.get(*name))
        .cloned()
        .collect()
}

/// The positive control of
/// `the_callers_git_environment_reaches_no_git_of_these_tests` (#420, from
/// its fourth review): without the isolation, the probe fires. `probe`'s
/// environment given back to the `git status` nomd's `changed_files` runs
/// (`git_cmd`, which takes it off, then the environment), in a repository
/// with a commit and a file changed since, shows where it says (`Seen`):
/// with a hook of `core.fsmonitor`, its file written, which a path the
/// shell splits (a space in `outside`) would not write, the status
/// passing all the same.
fn shows_where_it_says(outside: &Path, repo: &Path, probe: &CallersGitEnvironment) {
    let before = everything_under(outside);
    let status = git_cmd()
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .envs(probe.env.iter().map(|(k, v)| (k, v)))
        .current_dir(repo)
        .output()
        .unwrap();
    let changed = changes(&before, &everything_under(outside));
    let shown = match probe.seen {
        Seen::Fails => !status.status.success(),
        Seen::Writes(name) => changed.iter().any(|c| c.starts_with(name)),
    };
    assert!(
        shown,
        "{:?}, given to a git status, did not show (changed: {changed:?}): the probe sees nothing\n{}",
        probe.env,
        String::from_utf8_lossy(&status.stderr)
    );
}

/// Every file and folder under `dir`, each file with its bytes.
fn everything_under(dir: &Path) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
    let mut found = std::collections::BTreeMap::new();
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

/// #420, from its second review: a fixture's git commands make and fill
/// the test's own repository whatever git environment the tests were run
/// with (`without_callers_git_env`): its `.git`, its index, and no entry
/// assume-unchanged (`h` in `git ls-files -v`), as `core.ignoreStat` makes
/// every one `git add` and `git commit` touch.
/// `the_callers_git_environment_reaches_no_git_of_these_tests` runs it in
/// each of `callers_git_environments`.
#[test]
fn fixtures_are_made_out_of_the_callers_git_environment() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    sh(d, &["init", "-q", "-b", "main"]);
    sh(d, &["config", "user.name", "t"]);
    sh(d, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "init"]);
    assert_eq!(out(d, &["rev-parse", "--git-dir"]), ".git");
    assert!(d.join(".git/index").is_file());
    assert_eq!(out(d, &["ls-files", "-v"]), "H a.txt");
}

/// The tests whose git commands write and read the worktree and the
/// index, and check what they find: the fixture's own and the two of
/// #420, whose nomd reads with `git status` and `git diff-index`.
const READS_THE_WORKTREE: [&str; 3] = [
    "fixtures_are_made_out_of_the_callers_git_environment",
    "reading_git_never_takes_the_index_lock",
    "file_moved_to_finds_a_rename_only_the_worktree_holds",
];

/// #420, from its second, third and fourth reviews: the git environment
/// `cargo test` comes with reaches no git command of the other tests of
/// this file, neither their fixtures' (`git_cmd`) nor nomd's reads (in
/// the child `runs_without_git_config` runs each of them in). Each of
/// `callers_git_environments` is set in a child of this binary that runs
/// its tests, the five children at once: every test named is one `--list`
/// gives, they all pass, and nothing in `outside` changed, nothing made
/// there (`repo.git`, `trace`, `fsmonitor-count-ran`,
/// `fsmonitor-parameters-ran`). Then each environment, given to a git
/// status, shows where it says (`shows_where_it_says`): nothing seen
/// above is nothing there. `outside` has a space and a `'` in its name,
/// which every path to it in a configuration the shell reads has to
/// survive (`sq`).
#[test]
fn the_callers_git_environment_reaches_no_git_of_these_tests() {
    const THIS: &str = "the_callers_git_environment_reaches_no_git_of_these_tests";
    let this = || process::command(std::env::current_exe().unwrap());
    let listed = this().arg("--list").output().unwrap();
    assert!(listed.status.success());
    let every_test: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|l| l.strip_suffix(": test"))
        .map(str::to_owned)
        .collect();
    let outside = tempfile::Builder::new()
        .prefix("nomd's outside ")
        .tempdir()
        .unwrap();
    let o = outside.path();
    make_outside(o);
    let before = everything_under(o);
    let children: Vec<_> = callers_git_environments(o)
        .into_iter()
        .map(|probe| {
            let tests: Vec<String> = match probe.tests {
                Some(named) => named.iter().map(|t| (*t).to_owned()).collect(),
                None => every_test.iter().filter(|t| *t != THIS).cloned().collect(),
            };
            let unknown: Vec<&String> = tests.iter().filter(|t| !every_test.contains(t)).collect();
            assert!(unknown.is_empty(), "no test {unknown:?} in this file");
            let child = this()
                .args(&tests)
                .args(["--exact", "--nocapture"])
                .env_remove(CHILD_WITHOUT_GIT_CONFIG)
                .envs(probe.env.iter().map(|(k, v)| (k, v)))
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            (probe, tests.len(), child)
        })
        .collect();
    let mut failed = String::new();
    for (probe, tests, child) in children {
        let child = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        let passed = format!("test result: ok. {tests} passed");
        if !(child.status.success() && stdout.contains(&passed)) {
            let stderr = String::from_utf8_lossy(&child.stderr);
            failed += &format!("\n== with {:?}:\n{stdout}\n{stderr}", probe.env);
        }
    }
    let changed = changes(&before, &everything_under(o));
    assert!(
        failed.is_empty() && changed.is_empty(),
        "changed out of the tests: {changed:?}{failed}"
    );

    let repo = tempfile::tempdir().unwrap();
    let r = repo.path();
    sh(r, &["init", "-q", "-b", "main"]);
    sh(r, &["config", "user.name", "t"]);
    sh(r, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(r.join("a.txt"), "a\n").unwrap();
    sh(r, &["add", "-A"]);
    sh(r, &["commit", "-qm", "init"]);
    std::fs::write(r.join("a.txt"), "b\n").unwrap();
    for probe in callers_git_environments(o) {
        shows_where_it_says(o, r, &probe);
    }
}

#[test]
fn outside_git_nothing_changed() {
    if !runs_without_git_config("outside_git_nothing_changed") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    assert!(git::changed_files(dir.path()).is_empty());
    assert_eq!(git::head_commit(dir.path()), None);
}

/// The database of `cwd` as the hooks before every tool call find it
/// (#202): from the `.git` entries, git asked only where its environment
/// sets the repository.
fn find_by_entries(cwd: &Path) -> Option<PathBuf> {
    let git = location::git_set_by_env(cwd);
    location::places(cwd, git.as_ref(), location::Reach::Own)
        .nearest()
        .unwrap()
}

/// #299: what the `.git` entries say (the hooks before every tool call)
/// gives the database `location::find` gives, from the main worktree and
/// from the others, inside it (`.claude/worktrees/`) or beside it. A
/// `.nomd` in a subfolder of the repository (a project copied into it)
/// does not come before the database in git; without that one, the nearest
/// `.nomd` is the database, then the one made before `git init` at the
/// root of the main worktree (#194), which every worktree shares.
#[test]
fn finding_without_git_gives_what_find_gives() {
    if !runs_without_git_config("finding_without_git_gives_what_find_gives") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("repo");
    std::fs::create_dir(&d).unwrap();
    sh(&d, &["init", "-q", "-b", "main"]);
    sh(&d, &["config", "user.name", "t"]);
    sh(&d, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    sh(&d, &["add", "-A"]);
    sh(&d, &["commit", "-qm", "init"]);
    let inside = d.join(".claude").join("worktrees").join("w");
    let beside = tmp.path().join("repo-feat");
    for (wt, branch) in [(&inside, "w"), (&beside, "feat")] {
        let path = wt.to_str().unwrap();
        sh(&d, &["worktree", "add", "-q", "-b", branch, path]);
    }
    let roots = [&d, &inside, &beside];

    let make = |p: &Path| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    };
    let in_git = d.join(".git").join("nomd").join("state.db");
    let copied = |root: &Path| root.join("tools").join(".nomd").join("state.db");
    let deep = |root: &Path| root.join("tools").join("deep");
    make(&in_git);
    for root in roots {
        make(&copied(root));
        std::fs::create_dir_all(deep(root)).unwrap();
    }
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    let both = |cwd: &Path| {
        let found = location::find(cwd).unwrap().map(|p| canonical(&p));
        let without = find_by_entries(cwd).map(|p| canonical(&p));
        assert_eq!(without, found, "from {cwd:?}");
        found
    };
    for root in roots {
        for cwd in [root.to_path_buf(), root.join("tools"), deep(root)] {
            assert_eq!(both(&cwd), Some(canonical(&in_git)), "{cwd:?}");
        }
    }

    // Without the one in git: the nearest `.nomd` in the worktree.
    std::fs::remove_file(&in_git).unwrap();
    for root in roots {
        assert_eq!(both(root), None, "{root:?}");
        for cwd in [root.join("tools"), deep(root)] {
            assert_eq!(both(&cwd), Some(canonical(&copied(root))), "{cwd:?}");
        }
    }

    // Then the one at the root of the main worktree.
    let before_git = d.join(".nomd").join("state.db");
    make(&before_git);
    for root in roots {
        assert_eq!(both(root), Some(canonical(&before_git)), "{root:?}");
        assert_eq!(both(&deep(root)), Some(canonical(&copied(root))));
    }
}

/// #455: every place on the way up comes in one list, in the order `find`
/// takes them (`location::places`), the same read with git and from the
/// `.git` entries: a repository nested in another first, its database in
/// git before the `.nomd` below its root (#299); then the one it is in,
/// the same way, with the one made before `git init` at its root (#194);
/// then the `.nomd` of the folder outside git above them. The first of the
/// folder's own places is what `find` gives, and a repository with no
/// database of its own has none, whatever is above it (#290).
#[test]
fn every_place_on_the_way_up_comes_in_the_order_find_takes_them() {
    if !runs_without_git_config("every_place_on_the_way_up_comes_in_the_order_find_takes_them") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let outer = t.join("repo");
    let nested = outer.join("x").join("nested");
    let cwd = nested.join("s").join("deep");
    std::fs::create_dir_all(&cwd).unwrap();
    for r in [&outer, &nested] {
        sh(r, &["init", "-q", "-b", "main"]);
    }
    let db = |dir: &Path, sub: &str| dir.join(sub).join("state.db");
    let dbs = [
        db(&nested, ".git/nomd"),
        db(&nested, "s/.nomd"),
        db(&outer, ".git/nomd"),
        db(&outer, "x/.nomd"),
        db(&outer, ".nomd"),
        db(t, ".nomd"),
    ];
    for p in &dbs {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    // The places from `cwd`, up to the folder outside git (what is above
    // the temporary folder is the machine's), and how many are its own.
    let listed = |git: Option<&git::GitInfo>| -> (Vec<PathBuf>, usize) {
        let places = location::places(&cwd, git, location::Reach::All);
        let list = places
            .list
            .into_iter()
            .map_while(|f| f.ok().map(|f| canonical(&f.db)))
            .take_while(|p| p.starts_with(canonical(t)))
            .collect();
        (list, places.own)
    };
    let info = || git::info(&cwd).unwrap();
    let all = |from: usize| dbs[from..].iter().map(|p| canonical(p)).collect::<Vec<_>>();
    assert_eq!(listed(None), (all(0), 2));
    assert_eq!(listed(Some(&info())), (all(0), 2));
    let found = || {
        let with = location::find(&cwd).unwrap().map(|p| canonical(&p));
        let without = find_by_entries(&cwd).map(|p| canonical(&p));
        assert_eq!(with, without);
        with
    };
    assert_eq!(found(), Some(canonical(&dbs[0])));

    // Without the one in git, the `.nomd` below its root.
    std::fs::remove_file(&dbs[0]).unwrap();
    assert_eq!(listed(None), (all(1), 1));
    assert_eq!(listed(Some(&info())), (all(1), 1));
    assert_eq!(found(), Some(canonical(&dbs[1])));

    // Without it, none of its own: never one of those above.
    std::fs::remove_file(&dbs[1]).unwrap();
    assert_eq!(listed(None), (all(2), 0));
    assert_eq!(listed(Some(&info())), (all(2), 0));
    assert_eq!(found(), None);
}

/// #820: a database comes once in the places, also when the folder's path
/// is not spelled as git spells it: through a link (macOS's temporary
/// folder), or, on Windows, with a short 8.3 name (GitHub's runners) or,
/// as here, which needs no privilege, in another case. Git's word is
/// written by hand, with the real paths, so that the two spellings differ
/// on every machine.
#[test]
fn a_database_comes_once_however_the_folder_is_spelled() {
    let tmp = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
    let git_dir = real.join(".git");
    for sub in ["nomd", "objects", "refs"] {
        std::fs::create_dir_all(git_dir.join(sub)).unwrap();
    }
    std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(real.join("deep")).unwrap();
    std::fs::create_dir(real.join(".nomd")).unwrap();
    let dbs = [git_dir.join("nomd/state.db"), real.join(".nomd/state.db")];
    for db in &dbs {
        std::fs::write(db, "").unwrap();
    }
    #[cfg(unix)]
    let spelled = {
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        link
    };
    #[cfg(not(unix))]
    let spelled = tmp.path().join("REPO");
    assert_ne!(spelled, real);
    let info = git::GitInfo {
        common_dir: git_dir,
        toplevel: real,
        branch: None,
    };
    let expected = dbs.map(|p| std::fs::canonicalize(p).unwrap());
    for git in [Some(&info), None] {
        let places = location::places(&spelled.join("deep"), git, location::Reach::Own);
        let list: Vec<_> = places
            .list
            .into_iter()
            .map(|f| std::fs::canonicalize(f.unwrap().db).unwrap())
            .collect();
        assert_eq!((list, places.own), (expected.to_vec(), 2), "{git:?}");
    }
}

/// #455: a `.git` entry is a repository's when git takes it for one, read
/// the same with git and from the `.git` entries (the hooks before every
/// tool call). A `.git` folder git goes past (empty, a copy without its
/// `HEAD`, its `objects` or its `refs`, a `HEAD` that is no ref into
/// `refs/` nor an object id) is a plain folder, whatever it holds: its
/// `.nomd` comes after the database in git of the repository it is in
/// (#299), and a database in its `nomd` folder is no repository's. One git
/// takes is a repository's, whose database comes first. Each is checked
/// against what git says.
#[test]
fn a_git_folder_git_does_not_take_for_a_repository_is_a_plain_folder() {
    if !runs_without_git_config("a_git_folder_git_does_not_take_for_a_repository_is_a_plain_folder")
    {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let outer = t.join("repo");
    let tools = outer.join("tools");
    let cwd = tools.join("deep");
    std::fs::create_dir_all(&cwd).unwrap();
    sh(&outer, &["init", "-q", "-b", "main"]);
    let make = |p: &Path| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    };
    let dot_git = tools.join(".git");
    let outer_db = outer.join(".git").join("nomd").join("state.db");
    let below = tools.join(".nomd").join("state.db");
    let in_dot_git = dot_git.join("nomd").join("state.db");
    make(&outer_db);
    make(&below);
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    let listed = |git: Option<&git::GitInfo>| -> (Vec<PathBuf>, usize) {
        let places = location::places(&cwd, git, location::Reach::All);
        let list = places
            .list
            .into_iter()
            .map_while(|f| f.ok().map(|f| canonical(&f.db)))
            .take_while(|p| p.starts_with(canonical(t)))
            .collect();
        (list, places.own)
    };

    let head = Some("ref: refs/heads/main\n");
    let folder = None;
    // What tools/.git holds, by name: a file with its text, or a folder.
    type Entries<'a> = &'a [(&'a str, Option<&'a str>)];
    let cases: [(&str, Entries); 9] = [
        ("empty", &[]),
        ("only HEAD", &[("HEAD", head)]),
        ("no refs", &[("HEAD", head), ("objects", folder)]),
        ("no objects", &[("HEAD", head), ("refs", folder)]),
        (
            "HEAD no ref",
            &[
                ("HEAD", Some("main\n")),
                ("objects", folder),
                ("refs", folder),
            ],
        ),
        (
            "HEAD out of refs/",
            &[
                ("HEAD", Some("ref: heads/main\n")),
                ("objects", folder),
                ("refs", folder),
            ],
        ),
        // Git asks that refs can be searched: on Windows, only that it is
        // there.
        (
            "refs a file",
            &[("HEAD", head), ("objects", folder), ("refs", Some(""))],
        ),
        (
            "a repository's",
            &[("HEAD", head), ("objects", folder), ("refs", folder)],
        ),
        (
            "detached",
            &[
                ("HEAD", Some("0123456789abcdef0123456789abcdef01234567\n")),
                ("objects", folder),
                ("refs", folder),
            ],
        ),
    ];
    let mut taken = Vec::new();
    for (case, entries) in cases {
        let _ = std::fs::remove_dir_all(&dot_git);
        std::fs::create_dir(&dot_git).unwrap();
        for (name, text) in entries {
            match text {
                Some(text) => std::fs::write(dot_git.join(name), text).unwrap(),
                None => std::fs::create_dir(dot_git.join(name)).unwrap(),
            }
        }
        make(&in_dot_git);
        let info = git::info(&cwd).unwrap();
        let repository = canonical(&info.toplevel) == canonical(&tools);
        let expected: Vec<_> = if repository {
            taken.push(case);
            [&in_dot_git, &below, &outer_db]
                .iter()
                .map(|p| canonical(p))
                .collect()
        } else {
            [&outer_db, &below].iter().map(|p| canonical(p)).collect()
        };
        assert_eq!(listed(None), (expected.clone(), 2), "{case}");
        assert_eq!(listed(Some(&info)), (expected.clone(), 2), "{case}");
        let with = location::find(&cwd).unwrap().map(|p| canonical(&p));
        let without = find_by_entries(&cwd).map(|p| canonical(&p));
        assert_eq!(with, Some(expected[0].clone()), "{case}");
        assert_eq!(without, with, "{case}");
    }
    let mut expected = vec!["a repository's", "detached"];
    if cfg!(windows) {
        expected.insert(0, "refs a file");
    }
    assert_eq!(taken, expected);
}

/// The case of `the_git_environment_counts_in_the_places_as_it_does_for_git`
/// a child of this binary runs, and the folder it runs it in.
const GIT_ENV_CASE: &str = "NOMD_TEST_GIT_ENV_CASE";
const GIT_ENV_ROOT: &str = "NOMD_TEST_GIT_ENV_ROOT";

/// A case of `the_git_environment_counts_in_the_places_as_it_does_for_git`.
struct GitEnvCase {
    name: &'static str,
    /// Git's variables, `{root}` for the case's folder.
    env: &'static [(&'static str, &'static str)],
    /// The databases on the way up from `repo/tools/deep`, by where they
    /// are (`git_env_case`).
    expected: Vec<&'static str>,
    /// Whether the `.git` entries, read without git, give them too: the
    /// variables are ones they count as git does, none that sets the
    /// repository where they do not say (`location::SET_BY_ENV`).
    from_the_entries: bool,
    /// `tools/.git` a file with this text instead of the folder.
    git_file: Option<&'static str>,
}

fn git_env_cases() -> Vec<GitEnvCase> {
    let case = |name, env, expected, from_the_entries| GitEnvCase {
        name,
        env,
        expected,
        from_the_entries,
        git_file: None,
    };
    let git_file = |name, env, expected| GitEnvCase {
        git_file: Some("gitdir: ../../other/.git\n"),
        ..case(name, env, expected, true)
    };
    let nested = vec!["tools/.git", "tools/.nomd", "repo/.git"];
    let project = vec!["repo/.git", "tools/.nomd"];
    let none = vec!["tools/.nomd"];
    // Git asks that what is there can be searched (`access` with `X_OK`):
    // on Windows, only that it is there; elsewhere a file that is not
    // executable is not.
    let a_file = if cfg!(windows) {
        nested.clone()
    } else {
        none.clone()
    };
    vec![
        case("no variable", &[], project.clone(), true),
        case(
            "objects elsewhere",
            &[("GIT_OBJECT_DIRECTORY", "{root}/ext")],
            nested.clone(),
            true,
        ),
        // Relative: from the folder git runs in.
        case(
            "objects elsewhere, relative",
            &[("GIT_OBJECT_DIRECTORY", "../../../ext")],
            nested.clone(),
            true,
        ),
        case(
            "objects relative, not there from the folder",
            &[("GIT_OBJECT_DIRECTORY", "ext")],
            none.clone(),
            true,
        ),
        case(
            "objects not there",
            &[("GIT_OBJECT_DIRECTORY", "{root}/gone")],
            none.clone(),
            true,
        ),
        case(
            "objects empty",
            &[("GIT_OBJECT_DIRECTORY", "")],
            none.clone(),
            true,
        ),
        case(
            "objects a file",
            &[("GIT_OBJECT_DIRECTORY", "{root}/afile")],
            a_file,
            true,
        ),
        // The common dir of every repository, another one's: tools/.git,
        // which has no `objects`, is one with it, and its database is that
        // one's; so is the project's.
        case(
            "common dir elsewhere",
            &[("GIT_COMMON_DIR", "{root}/other/.git")],
            vec!["other/.git", "tools/.nomd"],
            true,
        ),
        case(
            "common dir not there",
            &[("GIT_COMMON_DIR", "{root}/gone")],
            none.clone(),
            true,
        ),
        // Git looks for its parts from the folder it runs in, and gives it
        // from the root of the worktree: `{root}/.git`, with no database.
        case(
            "common dir relative",
            &[("GIT_COMMON_DIR", "../../.git")],
            vec!["tools/.nomd", "repo/.git"],
            false,
        ),
        // No repository looked for: that one, the folder its worktree.
        case(
            "another repository",
            &[("GIT_DIR", "{root}/other/.git")],
            vec!["other/.git", "repo/.git", "tools/.nomd"],
            false,
        ),
        // A `.git` file: the git dir it names, whose common dir is that
        // one, or the one the environment gives.
        git_file(
            "a .git file",
            &[],
            vec!["other/.git", "tools/.nomd", "repo/.git"],
        ),
        git_file(
            "a .git file, common dir elsewhere",
            &[("GIT_COMMON_DIR", "{root}/repo/.git")],
            project.clone(),
        ),
    ]
}

/// #455: git's environment counts in which `.git` folders are a
/// repository's, and in their common dir, as it does for git
/// (`is_git_directory` and `get_common_dir` in its `setup.c`): with
/// `GIT_OBJECT_DIRECTORY`, a `.git` folder with a `HEAD` and `refs` and
/// no `objects` (a repository made with the variable set) is one while
/// what it names is there, and none is when it is not, or empty; with
/// `GIT_COMMON_DIR`, every one has that common dir. Where the environment
/// sets the repository with no `.git` entry to read it from (`GIT_DIR`,
/// a relative `GIT_COMMON_DIR`, which git gives from the root of the
/// worktree), git is asked. Each case runs in a child of this binary given
/// its variables, and no other test sees them; its places, read with what
/// git says and from the `.git` entries, are checked against what git
/// says.
#[test]
fn the_git_environment_counts_in_the_places_as_it_does_for_git() {
    const THIS: &str = "the_git_environment_counts_in_the_places_as_it_does_for_git";
    if let (Some(case), Some(root)) = (
        std::env::var_os(GIT_ENV_CASE),
        std::env::var_os(GIT_ENV_ROOT),
    ) {
        let case = git_env_cases()
            .into_iter()
            .find(|c| case == c.name)
            .unwrap();
        git_env_case(Path::new(&root), &case);
        return;
    }
    let children: Vec<_> = git_env_cases()
        .into_iter()
        .map(|case| {
            let root = tempfile::tempdir().unwrap();
            let at = root.path().to_str().unwrap().to_owned();
            let mut cmd = process::command(std::env::current_exe().unwrap());
            without_callers_git_env(&mut cmd)
                .args([THIS, "--exact", "--nocapture"])
                .env(CHILD_WITHOUT_GIT_CONFIG, "1")
                .env(GIT_ENV_CASE, case.name)
                .env(GIT_ENV_ROOT, root.path());
            for (name, value) in case.env {
                cmd.env(name, value.replace("{root}", &at));
            }
            let child = cmd
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            (case.name, root, child)
        })
        .collect();
    let mut failed = String::new();
    for (name, _root, child) in children {
        let child = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        if !(child.status.success() && stdout.contains("test result: ok. 1 passed")) {
            let stderr = String::from_utf8_lossy(&child.stderr);
            failed += &format!("\n== {name}:\n{stdout}\n{stderr}");
        }
    }
    assert!(failed.is_empty(), "{failed}");
}

/// A case of `the_git_environment_counts_in_the_places_as_it_does_for_git`,
/// in the folder `root`, in a process given its variables: the project
/// `repo`, with `tools/.git` a `HEAD` and `refs` and no `objects` in it
/// (or the case's file), beside the repository `other`, the folder `ext`
/// and the file `afile`; a database in each one's `.git` and in
/// `tools/.nomd`. The fixture's git commands run without the variables
/// (`git_cmd`); nomd's reads, here, with them.
fn git_env_case(root: &Path, case: &GitEnvCase) {
    let outer = root.join("repo");
    let other = root.join("other");
    let tools = outer.join("tools");
    let cwd = tools.join("deep");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::create_dir_all(root.join("ext")).unwrap();
    std::fs::write(root.join("afile"), "").unwrap();
    for r in [&outer, &other] {
        sh(r, &["init", "-q", "-b", "main"]);
    }
    let dot_git = tools.join(".git");
    let mut dbs = vec!["tools/.nomd", "repo/.git", "other/.git"];
    match case.git_file {
        Some(text) => std::fs::write(&dot_git, text).unwrap(),
        None => {
            std::fs::create_dir_all(dot_git.join("refs")).unwrap();
            std::fs::write(dot_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            dbs.push("tools/.git");
        }
    }
    let db = |at: &str| match at {
        "tools/.git" => dot_git.join("nomd").join("state.db"),
        "tools/.nomd" => tools.join(".nomd").join("state.db"),
        "repo/.git" => outer.join(".git").join("nomd").join("state.db"),
        "other/.git" => other.join(".git").join("nomd").join("state.db"),
        _ => unreachable!("{at}"),
    };
    for at in dbs {
        std::fs::create_dir_all(db(at).parent().unwrap()).unwrap();
        std::fs::write(db(at), "").unwrap();
    }
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    // The databases on the way up, below `root` (what is above it is the
    // machine's), each once: one found by git and from the `.git` entries
    // may come again, spelled each one's way (`location::Places`).
    let listed = |git: Option<&git::GitInfo>| -> Vec<PathBuf> {
        let mut list = Vec::new();
        for found in location::places(&cwd, git, location::Reach::All).list {
            let Ok(found) = found else { break };
            let db = canonical(&found.db);
            if !db.starts_with(canonical(root)) {
                break;
            }
            if !list.contains(&db) {
                list.push(db);
            }
        }
        list
    };
    let name = case.name;
    let expected: Vec<_> = case.expected.iter().map(|at| canonical(&db(at))).collect();
    let info = git::info(&cwd);
    assert_eq!(
        listed(info.as_ref()),
        expected,
        "{name}, with git: {info:?}"
    );
    if case.from_the_entries {
        assert_eq!(listed(None), expected, "{name}, from the .git entries");
    }
    let with = location::find(&cwd).unwrap().map(|p| canonical(&p));
    let without = find_by_entries(&cwd).map(|p| canonical(&p));
    assert_eq!(with, expected.first().cloned(), "{name}");
    assert_eq!(without, with, "{name}");
}

/// #341: a git that fails in a repository is told apart from a folder
/// outside git, and the markdown inventory does not fall back to walking
/// the folders, which would take the files git ignores.
#[test]
fn a_git_that_fails_in_a_repository_is_told_from_no_repository() {
    common::out_of_git_env!();
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    assert_eq!(git::read(d), Ok(None));
    assert_eq!(git::list_files(d), Ok(None));
    sh(d, &["init", "-q", "-b", "main"]);
    let info = git::read(d).unwrap().unwrap();
    assert_eq!(info.branch.as_deref(), Some("main"));
    // Inside `.git` there is no worktree: git's word, not a failure.
    assert_eq!(git::read(&d.join(".git")), Ok(None));

    std::fs::write(d.join(".gitignore"), "ignored.md\n").unwrap();
    std::fs::write(d.join("ignored.md"), "# Ignored\n").unwrap();
    std::fs::write(d.join(".git").join("config"), "[core\n").unwrap();
    let failed = git::read(d).unwrap_err();
    assert!(failed.why.contains("bad config"), "{failed}");
    assert!(git::list_files(d).is_err());
    assert!(git::info(d).is_none());
    assert!(location::default_path(d).is_err());
    let s = nomd_core::Store::open_in_memory(nomd_core::Actor::default()).unwrap();
    let err = nomd_core::mdarchive::scan(&s, d, &[]).unwrap_err();
    assert!(err.to_string().contains("git did not answer"), "{err}");
}

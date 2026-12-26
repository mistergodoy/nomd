//! The git of a test's own use, its fixture and its checks, out of the
//! machine's git configuration and of the caller's git environment
//! ([`command`]); and what a git left in the `.git` of a repository.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tempfile::TempDir;

use super::command;

pub fn git_cmd() -> Command {
    command("git")
}

/// `git <args>` in `dir`, which has to work: what it printed.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_cmd().args(args).current_dir(dir).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Makes `dir`, a folder that exists, a repository on `branch`, with who
/// its commits are by.
pub fn new_repo(dir: &Path, branch: &str) {
    git(dir, &["init", "-q", "-b", branch]);
    git(dir, &["config", "user.name", "t"]);
    git(dir, &["config", "user.email", "t@example.invalid"]);
}

/// A new repository on `main`, `a.txt` in its one commit.
pub fn repo_of_one_commit() -> TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    new_repo(dir, "main");
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "a"]);
    tmp
}

/// A worktree of `repo` at `at`, on a new branch `branch`.
pub fn add_worktree(repo: &Path, branch: &str, at: &Path) {
    let at = at.to_str().unwrap();
    git(repo, &["worktree", "add", "-q", "-b", branch, at]);
}

/// 2001: a time no file of a repository made by a test has.
fn in_2001() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_000_000_000)
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

/// Takes the modification time of `path` back to 2001: its stat no longer
/// matches the index, so the next refresh of the index rewrites it.
pub fn stat_changed(path: &Path) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(in_2001())
        .unwrap();
}

/// Takes the modification time of the directory `dir` back to 2001, and
/// gives it as the filesystem keeps it.
fn dir_back_to_2001(dir: &Path) -> SystemTime {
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

/// Puts the modification time of the index `index` a day ahead, and gives
/// it as the filesystem keeps it. No file is then as new as the index, so
/// none of its entries is "racy", which makes `git status` with the locks
/// write it again with the same bytes (2.43, 2.52 and 2.55 do, with the
/// index no newer than a file); and an index written again, `index.lock`
/// renamed over it, has the time of the write.
fn index_ahead(index: &Path) -> SystemTime {
    let ahead = SystemTime::now() + Duration::from_secs(86_400);
    std::fs::File::options()
        .write(true)
        .open(index)
        .unwrap()
        .set_modified(ahead)
        .unwrap();
    modified(index)
}

/// The `.git` of a repository as it was, to tell whether a git wrote the
/// index or took its lock since (#420). A lock taken and let go with
/// nothing written leaves the index as it was, but moves the modification
/// time of `.git`, where git creates and removes it.
pub struct IndexWatch {
    git_dir: PathBuf,
    index: Vec<u8>,
    /// The modification time `.git` was given ([`dir_back_to_2001`]).
    at: SystemTime,
}

impl IndexWatch {
    /// The repository at `dir`, from now on.
    pub fn new(dir: &Path) -> Self {
        let git_dir = dir.join(".git");
        IndexWatch {
            index: std::fs::read(git_dir.join("index")).unwrap(),
            at: dir_back_to_2001(&git_dir),
            git_dir,
        }
    }

    fn index_changed(&self) -> bool {
        std::fs::read(self.git_dir.join("index")).unwrap() != self.index
    }

    /// `what`, run since, neither wrote the index nor took its lock.
    pub fn untouched(&self, what: &str) {
        assert!(!self.index_changed(), "{what} wrote the index");
        assert!(
            modified(&self.git_dir) == self.at,
            "{what} created or removed a file in .git: took .git/index.lock"
        );
    }

    /// The positive control of [`IndexWatch::untouched`]: with a file whose
    /// stat no longer matches the index ([`stat_changed`]), it sees a `git
    /// status` with the locks write the index; and a second one, with
    /// nothing left to refresh and the index newer than every file
    /// ([`index_ahead`]), only take the lock, as the modification time of
    /// the index, which does not move, shows.
    pub fn sees_the_locks(self) {
        let locked_status = || {
            let status = git_cmd()
                .args(["status", "--porcelain"])
                .env_remove("GIT_OPTIONAL_LOCKS")
                .current_dir(self.git_dir.parent().unwrap())
                .output()
                .unwrap();
            assert!(status.status.success());
        };
        locked_status();
        assert!(
            self.index_changed(),
            "git status with its locks did not write the index: nothing above was tested"
        );
        let index = self.git_dir.join("index");
        let index_at = index_ahead(&index);
        let at = dir_back_to_2001(&self.git_dir);
        locked_status();
        assert!(
            modified(&index) == index_at,
            "the second git status wrote the index: .git moved by that write, not only the lock"
        );
        assert!(
            modified(&self.git_dir) != at,
            "a lock taken and let go did not move .git: nothing above was tested"
        );
    }
}

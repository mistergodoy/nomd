//! What keeps git's configuration and environment out of the tests; only
//! std, so the unit tests of `nomd-core` take it too (`src/git.rs`).

use std::process::Command;

/// Out of the machine's git configuration (#420, #340): the system's and
/// the user's, where `commit.gpgsign` asks for a key at each commit of a
/// fixture, `core.hooksPath` runs the user's hooks in it,
/// `core.ignoreStat` marks every file `git add` and `git commit` touch
/// assume-unchanged, which `git status` then takes as never changed, and
/// `core.fsmonitor` makes the first read start git's daemon. Git for
/// Windows also reads `/dev/null` as an empty file.
pub const NO_GIT_CONFIG: [(&str, &str); 2] = [
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
];

/// `cmd` without the git environment of whoever runs the tests, then with
/// `NO_GIT_CONFIG` (#420, #340): every `GIT_...` of this process taken
/// off. `cargo test` run from a git hook, by an alias or under `git -c`
/// comes with them: `GIT_DIR` and `GIT_INDEX_FILE` would send a fixture's
/// `git init`, `git add` and `git commit` to another repository or index,
/// and nomd's reads with them; `GIT_CONFIG_COUNT` with its
/// `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>`, and
/// `GIT_CONFIG_PARAMETERS` (what `git -c` leaves to what it runs), bring
/// back configuration `NO_GIT_CONFIG` does not keep out. All of them, not
/// a list: the others change what a test reads too (`GIT_WORK_TREE`,
/// `GIT_OBJECT_DIRECTORY`, `GIT_OPTIONAL_LOCKS`...). What a test gives
/// after it (`GIT_TRACE`, `GIT_COMMITTER_DATE`) stays.
pub fn without_callers_git_env(cmd: &mut Command) -> &mut Command {
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(key);
        }
    }
    cmd.envs(NO_GIT_CONFIG)
}

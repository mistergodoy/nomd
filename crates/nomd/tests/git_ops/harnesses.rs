//! What nomd writes in the project for Codex and OpenCode, kept out of git,
//! and its work in Codex's sandbox.

use super::*;

/// A repository of [`repo`] that reads no excludes file of the user's
/// (`core.excludesFile`, by default `~/.config/git/ignore`): whether git
/// leaves `.codex/` out is up to the test.
fn repo_without_users_excludes() -> tempfile::TempDir {
    let tmp = repo();
    let d = tmp.path();
    let none = d.join(".git").join("no-excludes");
    std::fs::write(&none, "").unwrap();
    git(d, &["config", "core.excludesFile", none.to_str().unwrap()]);
    tmp
}

/// #649: `init --harness codex` writes in the worktree root's `.codex/`,
/// from any folder of it, and keeps that folder out of git with one line
/// in the repository's `info/exclude`, which every worktree reads: not
/// added twice, nor where git already leaves it out. Files of `.codex/`
/// git already has are said, since the exclude does not hide them.
#[test]
fn codexs_folder_is_kept_out_of_git() {
    let tmp = repo_without_users_excludes();
    let d = tmp.path();
    let sub = d.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    let exclude = d.join(".git").join("info").join("exclude");
    let lines = || {
        std::fs::read_to_string(&exclude)
            .unwrap()
            .lines()
            .filter(|l| l.contains(".codex"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let out = ok(&sub, &["init", "--harness", "codex"]);
    assert!(d.join(".codex").join("hooks.json").is_file(), "{out}");
    assert!(d.join(".codex").join("config.toml").is_file(), "{out}");
    assert!(!sub.join(".codex").exists(), "{out}");
    assert!(out.contains(".codex/ added to "), "{out}");
    assert!(!out.contains("git has files of .codex/"), "{out}");
    assert_eq!(lines(), [".codex/"]);
    assert!(git_out(d, &["status", "--porcelain"]).is_empty());

    let out = ok(&sub, &["init", "--harness", "codex"]);
    assert!(!out.contains(".codex/ added"), "{out}");
    assert_eq!(lines(), [".codex/"]);

    // Another worktree: its own .codex/, the same exclude.
    let wt = d.join("wt");
    add_worktree(d, "feat", &wt);
    let out = ok(&wt, &["init", "--harness", "codex"]);
    assert!(wt.join(".codex").join("hooks.json").is_file(), "{out}");
    assert!(!out.contains(".codex/ added"), "{out}");
    assert_eq!(lines(), [".codex/"]);
    assert!(
        !git_out(&wt, &["status", "--porcelain"]).contains(".codex"),
        "{out}"
    );

    // A line that already leaves it out, with no line break at the end.
    let tmp = repo_without_users_excludes();
    let d = tmp.path();
    let exclude = d.join(".git").join("info").join("exclude");
    std::fs::write(&exclude, "*.log\n/.codex").unwrap();
    let out = ok(d, &["init", "--harness", "codex"]);
    assert!(!out.contains(".codex/ added"), "{out}");
    assert_eq!(std::fs::read_to_string(&exclude).unwrap(), "*.log\n/.codex");
    std::fs::write(&exclude, "*.log").unwrap();
    std::fs::remove_dir_all(d.join(".codex")).unwrap();
    ok(d, &["init", "--harness", "codex"]);
    assert_eq!(
        std::fs::read_to_string(&exclude).unwrap(),
        "*.log\n.codex/\n"
    );

    // Review of f1a6e3e: the lines read as git reads them. One that takes
    // it back in after the one that leaves it out: the line goes after
    // both. A pattern other than its name, or a .gitignore's line, that
    // leaves it out: nothing added.
    // What git shows of .codex/ is said.
    let init = |d: &Path| {
        let out = ok(d, &["init", "--harness", "codex"]);
        let status = git_out(d, &["status", "--porcelain", "--untracked-files=all"]);
        assert_eq!(
            status.contains(".codex/"),
            out.contains("note: .codex/ was added") || out.contains("note: .codex/ is already in"),
            "{status}\n{out}"
        );
        out
    };
    std::fs::write(&exclude, ".codex/\n!/.codex/\n").unwrap();
    let out = init(d);
    assert!(out.contains(".codex/ added to "), "{out}");
    assert_eq!(
        std::fs::read_to_string(&exclude).unwrap(),
        ".codex/\n!/.codex/\n.codex/\n"
    );
    for (excluded, gitignore) in [(".c*\n", None), ("", Some("/.codex/\n"))] {
        std::fs::write(&exclude, excluded).unwrap();
        if let Some(text) = gitignore {
            std::fs::write(d.join(".gitignore"), text).unwrap();
        }
        let out = init(d);
        assert!(!out.contains(".codex/ added"), "{out}");
        assert_eq!(std::fs::read_to_string(&exclude).unwrap(), excluded);
    }
    // A .gitignore, read before info/exclude, that takes it back in: the
    // line goes in, and init says it does not hold.
    std::fs::write(d.join(".gitignore"), "!/.codex/\n").unwrap();
    let out = init(d);
    assert!(
        out.contains("note: .codex/ was added to ") && out.contains("!/.codex/"),
        "{out}"
    );
    assert!(!out.contains("git has files of .codex/"), "{out}");
    assert_eq!(std::fs::read_to_string(&exclude).unwrap(), ".codex/\n");
    // Review of 5ccdc59: run again, the line already there is not added
    // once more, and init says it does not hold.
    let out = init(d);
    assert!(
        out.contains("note: .codex/ is already in ") && !out.contains(".codex/ added"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&exclude).unwrap(), ".codex/\n");

    // Files of .codex/ in git: said.
    let tmp = repo_without_users_excludes();
    let d = tmp.path();
    std::fs::create_dir_all(d.join(".codex")).unwrap();
    std::fs::write(d.join(".codex").join("config.toml"), "model = \"o9\"\n").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "codex"]);
    let out = ok(d, &["init", "--harness", "codex"]);
    assert!(out.contains("git has files of .codex/"), "{out}");
}

/// Review of b6794c0 (#649): the lines of `info/exclude` are read with or
/// without case as git reads them, by the repository's `core.ignoreCase`.
/// `.codex/` then `!.CODEX/` in it, and a `.gitignore` that takes `.codex/`
/// back in: under `core.ignoreCase=false` the negation takes nothing back,
/// the file's last word on `.codex/` is nomd's line, and nothing is added
/// (`init` wrote it again); under `true` it does, and the line goes after
/// it. Without the `.gitignore`, git agrees.
#[test]
fn codexs_exclude_reads_case_as_git_does() {
    let tmp = repo_without_users_excludes();
    let d = tmp.path();
    let exclude = d.join(".git").join("info").join("exclude");
    let gitignore = d.join(".gitignore");
    let text = ".codex/\n!.CODEX/\n";
    let ignored = || {
        git_cmd()
            .args(["check-ignore", "-q", "--no-index", ".codex/"])
            .current_dir(d)
            .status()
            .unwrap()
            .success()
    };
    for (ignore_case, kept) in [("false", true), ("true", false)] {
        git(d, &["config", "core.ignoreCase", ignore_case]);
        std::fs::write(&exclude, text).unwrap();
        if gitignore.exists() {
            std::fs::remove_file(&gitignore).unwrap();
        }
        assert_eq!(ignored(), kept, "{ignore_case}");
        std::fs::write(&gitignore, "!/.codex/\n").unwrap();
        let out = ok(d, &["init", "--harness", "codex"]);
        let now = std::fs::read_to_string(&exclude).unwrap();
        if kept {
            assert_eq!(now, text, "{out}");
            assert!(out.contains("note: .codex/ is already in "), "{out}");
        } else {
            assert_eq!(now, format!("{text}.codex/\n"), "{out}");
            assert!(out.contains("note: .codex/ was added to "), "{out}");
        }
    }
}

/// The file at `path` read-only while it lives, as Codex's sandbox leaves
/// the database in `.git/` (#663); writable again when it goes, also when
/// the test fails. `None` when that does not stop this user (root, on
/// Unix).
struct ReadOnly(std::path::PathBuf);

impl ReadOnly {
    fn new(path: &Path) -> Option<Self> {
        let held = Self(path.to_owned());
        held.set(true);
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .is_err()
            .then_some(held)
    }

    // Only the file's own write bit comes back, on Unix: no one else's.
    #[allow(clippy::permissions_set_readonly_false)]
    fn set(&self, read_only: bool) {
        let mut permissions = std::fs::metadata(&self.0).unwrap().permissions();
        permissions.set_readonly(read_only);
        std::fs::set_permissions(&self.0, permissions).unwrap();
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// #663: the agent's nomd in Codex's sandbox (`workspace-write`, its
/// default), which leaves `.git/` read-only, the database in it, and
/// nomd's state folder, outside the workspace: here the database file
/// read-only and the state folder denied. In the shell of Codex's agent
/// (`CODEX_SESSION_ID`) its reads read: `ls` and `show` succeed and say
/// nothing of what they write on the side and cannot, the session's log,
/// the pull `show` counts and the note of the session's database. A write
/// fails saying to write with nomd's MCP tools; another error says
/// nothing of them, and a note that fails for another reason than the
/// sandbox's is said. In Claude Code's shell all of it is said, as before.
/// The sessions are opened by hooks, outside the sandbox, as Codex's are.
/// Review of b8ff3e4: `nomd handoff` with handoffs pending reads them
/// there too, without recording the read; and the shell is Codex's only
/// when the session is: a `CODEX_SESSION_ID` left where Claude Code's
/// agent runs nomd, or under another `NOMD_SESSION_ID`, says all of it as
/// Claude Code's shell does, and a `NOMD_SESSION_ID` with Codex's own
/// session is Codex's.
#[test]
fn the_agents_nomd_in_codexs_sandbox_reads_and_says_where_to_write() {
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["add", "A"]);
    // A handoff of a session of its own, pending: `nomd handoff` reads it,
    // and records the read inside a session.
    ok(d, &["handoff", "--summary", "S0 done", "--next", "N0 next"]);
    hook(d, "session-start", "019b-cx");
    hook(d, "session-start", "cc-1");
    let states = tempfile::tempdir().unwrap();
    let state = states.path().join("denied");
    std::fs::create_dir(&state).unwrap();
    std::fs::write(state.join("probe"), "").unwrap();
    // A folder the note cannot go in for another reason: `sessions` is a
    // file there.
    let odd = states.path().join("odd");
    std::fs::create_dir(&odd).unwrap();
    std::fs::write(odd.join("sessions"), "").unwrap();
    let db = d.join(".git").join("nomd").join("state.db");
    let (Some(_denied), Some(_read_only)) = (
        Denied::new(&state, &state.join("probe")),
        ReadOnly::new(&db),
    ) else {
        return;
    };
    // The agent's shell, with the session variables `vars` and no other.
    let agent = |vars: &[(&str, &str)], args: &[&str], state: &Path| {
        let mut cmd = nomd_cmd();
        for name in [
            "NOMD_SESSION_ID",
            "CLAUDE_CODE_SESSION_ID",
            "KIMI_CODE_SESSION_ID",
            "OPENCODE_SESSION_ID",
            "CODEX_SESSION_ID",
        ] {
            cmd.env_remove(name);
        }
        let out = cmd
            .env("NOMD_KIND_JUDGE", "off")
            .env_remove("NOMD_DB")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_STATE_DIR", state)
            .envs(vars.iter().copied())
            .args(args)
            .current_dir(d)
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        (
            out.status.success(),
            String::from_utf8(out.stdout).unwrap(),
            stderr,
        )
    };
    let codex: &[(&str, &str)] = &[("CODEX_SESSION_ID", "019b-cx")];
    let claude: &[(&str, &str)] = &[("CLAUDE_CODE_SESSION_ID", "cc-1")];
    let refused = "attempt to write a readonly database";
    let mcp = "nomd's MCP tools";
    let logged = "recording the command in the session's log";
    let pending = |out: &str| out.contains("S0 done") && out.contains("N0 next");

    let (read, out, err) = agent(codex, &["ls"], &state);
    assert!(read && out.contains("A") && err.is_empty(), "{out}{err}");
    let (read, out, err) = agent(codex, &["show", "1"], &state);
    assert!(
        read && out.starts_with("#1 A\n") && err.is_empty(),
        "{out}{err}"
    );
    let (read, out, err) = agent(codex, &["handoff"], &state);
    assert!(read && pending(&out) && err.is_empty(), "{out}{err}");
    let (wrote, _, err) = agent(codex, &["add", "B"], &state);
    assert!(
        !wrote && err.contains(refused) && err.contains(mcp),
        "{err}"
    );
    let (read, _, err) = agent(codex, &["show", "9"], &state);
    assert!(
        !read && err.contains("9 not found") && !err.contains(mcp),
        "{err}"
    );
    let (read, _, err) = agent(codex, &["ls"], &odd);
    assert!(read && err.contains("could not note"), "{err}");

    // Claude Code's shell, alone, with a CODEX_SESSION_ID left in it, and
    // under an adapter's NOMD_SESSION_ID of another session: the same.
    let both: &[(&str, &str)] = &[claude[0], codex[0]];
    let nomds: &[(&str, &str)] = &[("NOMD_SESSION_ID", "cc-1"), codex[0]];
    for shell in [claude, both, nomds] {
        let (read, _, err) = agent(shell, &["ls"], &state);
        assert!(read, "{shell:?}: {err}");
        assert!(err.contains(logged), "{shell:?}: {err}");
        assert!(
            err.contains("could not note") && !err.contains(mcp),
            "{shell:?}: {err}"
        );
        let (read, out, err) = agent(shell, &["show", "1"], &state);
        assert!(
            !read && out.starts_with("#1 A\n") && err.contains(refused),
            "{shell:?}: {err}"
        );
        let (read, out, err) = agent(shell, &["handoff"], &state);
        assert!(
            !read && pending(&out) && err.contains(refused),
            "{shell:?}: {out}{err}"
        );
        let (wrote, _, err) = agent(shell, &["add", "B"], &state);
        assert!(
            !wrote && err.contains(refused) && !err.contains(mcp),
            "{shell:?}: {err}"
        );
    }

    // NOMD_SESSION_ID with Codex's own session: Codex's shell.
    let same: &[(&str, &str)] = &[("NOMD_SESSION_ID", "019b-cx"), codex[0]];
    let (read, out, err) = agent(same, &["show", "1"], &state);
    assert!(
        read && out.starts_with("#1 A\n") && err.is_empty(),
        "{out}{err}"
    );
    let (wrote, _, err) = agent(same, &["add", "B"], &state);
    assert!(
        !wrote && err.contains(refused) && err.contains(mcp),
        "{err}"
    );
}

/// #651: `init --harness opencode` writes OpenCode's plugin, out of git,
/// once; a command trigger made after it turns the hook before shell
/// commands on (#708).
#[test]
fn opencodes_plugin_is_left_out_of_git_and_follows_the_rules() {
    let tmp = repo();
    let d = tmp.path();
    let init = ["init", "--harness", "opencode"];
    let plugin = d.join(".opencode/plugins/nomd/index.ts");
    let out = ok(d, &init);
    assert!(out.contains("OpenCode plugin installed"), "{out}");
    assert!(out.contains(".opencode/plugins/nomd/ added to"), "{out}");
    let text = std::fs::read_to_string(&plugin).unwrap();
    assert!(text.contains("const SHELL_RULES = false"), "{text}");
    let status = git_out(d, &["status", "--porcelain", "-uall"]);
    assert!(!status.contains(".opencode"), "{status}");
    let out = ok(d, &init);
    assert!(out.contains("OpenCode plugin already installed"), "{out}");
    assert!(!out.contains("added to"), "{out}");

    let out = run(d, &["rule", "add", "Tag", "--when-cmd", "git tag*"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("nomd added it: OpenCode"), "{said}");
    assert!(!said.contains("--hooks"), "{said}");
    let out = ok(d, &init);
    assert!(out.contains("OpenCode plugin already installed"), "{out}");
    let text = std::fs::read_to_string(&plugin).unwrap();
    assert!(text.contains("const SHELL_RULES = true"), "{text}");
}

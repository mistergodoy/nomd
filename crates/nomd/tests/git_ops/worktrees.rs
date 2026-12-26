//! The worktrees of one repository: one database, the branch and the settings
//! of the one the work is in, and the files that move in it.

use super::*;

/// The id `create_item` answered with (`created #N ...`).
fn created(text: &str) -> String {
    text.split('#')
        .nth(1)
        .and_then(|t| t.split(|c: char| !c.is_ascii_digit()).next())
        .unwrap_or_else(|| panic!("no id in: {text}"))
        .to_owned()
}

/// #454: the MCP server stays in the folder Claude Code started it in
/// (the root, on main), while the session goes into another worktree.
/// What a call writes from there takes that worktree's branch, as the CLI
/// in the agent's shell does: it shows pending on it, and the branch's
/// discard reverts it. `todo` goes by that worktree's focus. Without the
/// hook's record of the call, the worktree the session's hooks last read
/// HEAD in.
#[test]
fn mcp_writes_take_the_branch_of_the_worktree_the_call_comes_from() {
    let tmp = repo();
    let d = tmp.path();
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let mut mcp = Client::start(d, "cc-a");
    let wt = d.join(".claude").join("worktrees").join("feat");
    add_worktree(d, "feat", &wt);

    // Into the worktree in the same turn (EnterWorktree): no hook read
    // HEAD there yet.
    let there = created(&mcp.call_from(
        &wt,
        "cc-a",
        "tu-1",
        "create_item",
        serde_json::json!({"title": "Retry the upload from the worktree"}),
    ));
    assert_eq!(pending(d, &there).as_deref(), Some("feat"));
    // Back at the root: the base's, definitive.
    let root = created(&mcp.call_from(
        d,
        "cc-a",
        "tu-2",
        "create_item",
        serde_json::json!({"title": "Retry the download from the root"}),
    ));
    assert_eq!(pending(d, &root), None);

    // Each worktree's focus.
    assert_eq!(ok(&wt, &["focus", "imported"]), "focus: imported\n");
    let todo = mcp.call_from(&wt, "cc-a", "tu-3", "todo", serde_json::json!({}));
    assert!(todo.contains("focus: imported"), "{todo}");
    let todo = mcp.call_from(d, "cc-a", "tu-4", "todo", serde_json::json!({}));
    assert!(!todo.contains("focus:"), "{todo}");

    // No record of the call (the PreToolUse hook not installed): where
    // the session's hooks last read HEAD.
    hook(&wt, "prompt", "cc-a");
    let guessed = created(&mcp.call(
        "create_item",
        serde_json::json!({"title": "Retry the sync without the hook"}),
        None,
    ));
    assert_eq!(pending(d, &guessed).as_deref(), Some("feat"));
    mcp.close();

    // The branch's discard reverts what was written from its worktree.
    ok(d, &["branch", "discard", "feat", "--yes"]);
    let status = |id: &str| {
        ok(d, &["show", id, "--full"])
            .lines()
            .find_map(|l| l.strip_prefix("kind: task   status: ").map(str::to_owned))
            .unwrap_or_default()
    };
    assert!(
        status(&there).starts_with("discarded"),
        "{}",
        status(&there)
    );
    assert!(status(&root).starts_with("open"), "{}", status(&root));
}

/// #708: a command trigger adds the hook on shell commands to the settings
/// of the worktree the call comes from, not of the one the MCP server
/// started in; and to none when the rule goes into another database
/// (`--db`), which no hook opens.
#[test]
fn a_command_trigger_adds_the_hook_where_the_call_comes_from() {
    let tmp = repo();
    let d = tmp.path();
    let settings = |root: &Path| root.join(".claude").join("settings.local.json");
    let start = serde_json::json!({"hooks": {"SessionStart": [{"hooks": [
        {"type": "command", "command": "nomd", "args": ["hook", "session-start"]}]}]}})
    .to_string();
    let wt = d.join(".claude").join("worktrees").join("feat");
    add_worktree(d, "feat", &wt);
    for root in [d, wt.as_path()] {
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(settings(root), &start).unwrap();
    }

    let other = tempfile::tempdir().unwrap();
    let db = other.path().join("other.db");
    let db = db.to_str().unwrap();
    ok(d, &["--db", db, "init"]);
    let rule = [
        "--db",
        db,
        "rule",
        "add",
        "By hand",
        "--when-cmd",
        "git tag*",
    ];
    let said = ok(d, &rule);
    assert!(
        said.contains("will not fire") && said.contains("no hook was added"),
        "{said}"
    );
    assert_eq!(std::fs::read_to_string(settings(d)).unwrap(), start);

    hook(d, "session-start", "cc-a");
    let mut mcp = Client::start(d, "cc-a");
    let said = mcp.call_from(
        &wt,
        "cc-a",
        "tu-1",
        "create_rule",
        serde_json::json!({"text": "Tag by hand", "when_command": ["git tag*"]}),
    );
    mcp.close();
    assert!(said.contains("nomd added it: Claude Code"), "{said}");
    assert_eq!(std::fs::read_to_string(settings(d)).unwrap(), start);
    let there = std::fs::read_to_string(settings(&wt)).unwrap();
    assert!(there.contains("PowerShell"), "{there}");

    // Named by NOMD_DB (#796), which the harness may have too: added, with
    // a note that names the database the hooks open without it. The
    // project's own, named so, needs none.
    let by_env = |db: &Path| {
        let rule = ["rule", "add", "Push by hand", "--when-cmd", "git push*"];
        ok_env(d, &rule, None, &[("NOMD_DB", db)])
    };
    let said = by_env(Path::new(db));
    assert!(
        said.contains("nomd added it: Claude Code") && said.contains("which NOMD_DB names"),
        "{said}"
    );
    let own = d.join(".git").join("nomd").join("state.db");
    assert!(own.is_file());
    let said = by_env(&own);
    assert!(!said.contains("which NOMD_DB names"), "{said}");
}

/// #192: worktrees. One added finds the same database and writes on its
/// branch; its focus (kept by its root, #167) follows it when it is moved,
/// by its branch; a session left open in it ends once it is removed; a
/// focus with nowhere to go is dropped.
#[test]
fn adding_moving_and_removing_worktrees() {
    let tmp = repo();
    let d = tmp.path();
    let side = tempfile::tempdir().unwrap();
    let wt = side.path().join("wt");
    let wt_s = wt.to_str().unwrap();
    add_worktree(d, "feat", &wt);

    // The same database, the worktree's branch.
    hook(&wt, "session-start", "cc-w");
    ok(&wt, &["add", "On the worktree"]); // #1
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    assert_eq!(ok(&wt, &["focus", "imported"]), "focus: imported\n");
    ok(d, &["verify", "--fix"]);
    assert_eq!(ok(&wt, &["focus"]), "focus: imported\n", "untouched");
    // The session is active for the next `verify`, however long the
    // machine takes to get there: quiet for a minute in a folder that is
    // gone, it would end there, not at the removal (#731).
    let db = d.join(".git").join("nomd").join("state.db");
    let last_seen = |when: &str| {
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(&format!(
                "UPDATE sessions SET activity_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '{when}')
                  WHERE ended_at IS NULL;
                 UPDATE calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '{when}');"
            ))
            .unwrap();
    };
    last_seen("+1 hour");

    // Moved: the focus follows the branch to the new root.
    let moved = side.path().join("moved");
    git(d, &["worktree", "move", wt_s, moved.to_str().unwrap()]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("follows its branch"), "{report}");
    assert_eq!(ok(&moved, &["focus"]), "focus: imported\n");

    // Removed: the session left open there ends (after its quiet minute:
    // no hook and no call, #296).
    last_seen("-5 minutes");
    git(
        d,
        &["worktree", "remove", "--force", moved.to_str().unwrap()],
    );
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("in a worktree that was removed"),
        "{report}"
    );
    assert!(report.contains("is dropped"), "{report}");
    let open: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM sessions WHERE ended_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(open, 0);
    // The branch is still there, its work pending.
    assert!(active(d, "feat"));
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
}

/// #421: the markdown archive is one for every worktree, as the database
/// is, and a file's path is relative to the worktree it was archived
/// from. Asked back from another worktree, by `nomd md restore` or by
/// `md_done` with `keep` from a session working there, it goes into that
/// one, and the answer says where; archived in a worktree since removed,
/// into the one asking.
#[test]
fn putting_back_a_markdown_file_from_another_worktree() {
    let tmp = repo();
    let d = tmp.path();
    std::fs::create_dir_all(d.join("docs")).unwrap();
    std::fs::write(d.join("docs/notas.md"), "# Notas\n\n- Uma nota.\n").unwrap();
    std::fs::write(d.join("docs/guia.md"), "# Guia\n\n- Um passo.\n").unwrap();
    ok(d, &["md", "scan", "--apply"]);
    assert!(!d.join("docs/notas.md").exists());
    let side = tempfile::tempdir().unwrap();
    let feat = side.path().join("feat");
    add_worktree(d, "feat", &feat);
    let db = d.join(".git").join("nomd").join("state.db");
    let id = |path: &str| -> i64 {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row("SELECT id FROM md_files WHERE path = ?1", [path], |r| {
                r.get(0)
            })
            .unwrap()
    };

    // The reproduction (MD-13): from feat, back where it was.
    let notas = id("docs/notas.md").to_string();
    let said = ok(&feat, &["md", "restore", &notas]);
    assert!(
        said.starts_with(&format!("md #{notas}: put back at docs/notas.md in "))
            && said.contains("where it was archived from"),
        "{said}"
    );
    assert!(d.join("docs/notas.md").is_file());
    assert!(!feat.join("docs").exists());
    let ls = ok(&feat, &["md", "ls"]);
    assert!(
        ls.lines()
            .any(|l| l.contains("restored") && l.contains("docs/notas.md")),
        "{ls}"
    );
    // Asked again from feat: refused, nothing written in either.
    std::fs::write(d.join("docs/notas.md"), "# Notas, edited\n").unwrap();
    let again = run(&feat, &["md", "restore", &notas]);
    let err = String::from_utf8_lossy(&again.stderr);
    assert!(
        !again.status.success() && err.contains("was already put back"),
        "{err}"
    );
    assert!(!feat.join("docs").exists());
    assert_eq!(
        std::fs::read_to_string(d.join("docs/notas.md")).unwrap(),
        "# Notas, edited\n"
    );

    // A session working in feat, at the user's request.
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let mut mcp = Client::start(d, "cc-a");
    let said = mcp.call_from(
        &feat,
        "cc-a",
        "tu-1",
        "md_done",
        serde_json::json!({"id": id("docs/guia.md"), "keep": true, "note": "for people"}),
    );
    mcp.close();
    assert!(said.contains("where it was archived from"), "{said}");
    assert!(d.join("docs/guia.md").is_file());
    assert!(!feat.join("docs").exists());

    // Archived in feat, which is removed: into the worktree asking.
    std::fs::write(feat.join("plano.md"), "# Plano\n\n- Fazer.\n").unwrap();
    ok(&feat, &["md", "scan", "--apply"]);
    git(
        d,
        &["worktree", "remove", "--force", feat.to_str().unwrap()],
    );
    let said = ok(d, &["md", "restore", &id("plano.md").to_string()]);
    assert!(said.contains("is gone"), "{said}");
    assert!(d.join("plano.md").is_file());
}

/// #197: files that items name, moved or removed. `git mv` (staged or
/// committed) is followed by `verify --fix`, which moves the reference;
/// `git rm` is only reported, for open items. `git clean -fdx` leaves the
/// database (in .git) and the md archive (in .git/nomd) alone.
#[test]
fn moving_and_removing_files_items_name() {
    let tmp = repo();
    let d = tmp.path();
    for f in ["old.rs", "staged.rs", "gone.rs"] {
        std::fs::write(d.join(f), "x").unwrap();
    }
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "files"]);
    ok(d, &["add", "Rename the module", "--file", "old.rs"]); // #1
    ok(d, &["add", "Staged move", "--file", "staged.rs"]); // #2
    ok(d, &["add", "Dropped", "--file", "gone.rs"]); // #3

    std::fs::create_dir(d.join("src")).unwrap();
    git(d, &["mv", "old.rs", "src/new.rs"]);
    git(d, &["commit", "-qm", "move"]);
    git(d, &["mv", "staged.rs", "moved.rs"]);
    git(d, &["rm", "-q", "gone.rs"]);
    git(d, &["commit", "-qm", "rm", "--", "gone.rs"]);

    let report = ok(d, &["verify"]);
    assert!(report.contains("#1 old.rs -> src/new.rs"), "{report}");
    assert!(report.contains("#2 staged.rs -> moved.rs"), "{report}");
    assert!(
        report.contains("no longer in the worktree: #3 gone.rs"),
        "{report}"
    );
    ok(d, &["verify", "--fix"]);
    let one = ok(d, &["show", "1", "--full"]);
    assert!(
        one.contains("file: src/new.rs") && !one.contains("old.rs"),
        "{one}"
    );
    assert!(ok(d, &["show", "2", "--full"]).contains("file: moved.rs"));
    assert!(
        ok(d, &["show", "3", "--full"]).contains("file: gone.rs"),
        "kept"
    );
    let again = ok(d, &["verify"]);
    assert!(!again.contains("renamed file"), "{again}");

    // git clean -fdx: nothing of nomd is in the worktree.
    std::fs::write(d.join("junk.tmp"), "x").unwrap();
    git(d, &["clean", "-q", "-fdx"]);
    assert!(d.join(".git/nomd/state.db").is_file());
    assert!(ok(d, &["show", "1"]).contains("Rename the module"));
}

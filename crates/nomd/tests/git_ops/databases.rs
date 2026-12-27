//! The database a folder leads to: a repository nested in the project, one
//! with its objects elsewhere, a submodule, a folder on the way up that cannot
//! be read.

use super::*;

/// [`hook_with`], whether it succeeds or not.
fn hook_run(dir: &Path, event: &str, session: &str, more: serde_json::Value) -> Output {
    hook_run_env(dir, event, session, more, &[])
}

/// Holds the database at `db` whole, as long as the connection it returns
/// lives: no other connection reads it, and one that tries is busy past
/// its timeout.
fn hold_whole(db: &Path) -> rusqlite::Connection {
    let lock = rusqlite::Connection::open(db).unwrap();
    lock.execute_batch(
        "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
         UPDATE sessions SET ended_at = ended_at;",
    )
    .unwrap();
    let reader =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    reader.busy_timeout(std::time::Duration::ZERO).unwrap();
    assert!(
        reader
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get::<_, i64>(0))
            .is_err(),
        "held whole"
    );
    lock
}

/// `out` is a failure with exit code `code` (1; 2 for the message's hook,
/// which blocks it) whose message names the database at `db`: the one
/// that could not be read.
fn fails_naming(out: &Output, db: &Path, code: i32) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "{err}");
    // Git, on Windows, spells the folders before `nomd` with '/'.
    let slashes = |s: &str| s.replace('\\', "/");
    assert!(
        slashes(&err).contains(&slashes(&db.display().to_string())),
        "{err}"
    );
    assert!(!err.contains("nomd init"), "{err}");
}

/// #261: a session that goes into a repository nested in its project (a
/// clone in vendor/, with no database of its own) keeps its database: no
/// warning at every message, the project's commits make its Stop ask,
/// its nomd calls are recorded and its end ends it. Git is read in the
/// project, whose HEAD its handoff names. A session that starts inside
/// the nested repository has none (#196); once that one has a database,
/// a session that starts there uses it, and the project's session still
/// does not.
#[test]
fn a_session_inside_a_nested_repository_keeps_its_database() {
    let tmp = repo();
    let d = tmp.path();
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    // Not the project's: its commits leave it out.
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    new_repo(&lib, "main");
    commit(&lib, "l.txt");
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");

    // cd vendor/lib
    let out = hook(&lib, "prompt", "cc-a");
    assert!(!out.contains("nomd init"), "{out}");
    let asks = || hook(&lib, "stop", "cc-a").contains("record_session");
    assert!(!asks(), "nothing done");
    commit(d, "p.txt");
    assert!(asks(), "a commit of the project");
    ok_as(
        d,
        &["handoff", "--summary", "committed p", "--next", "go on"],
        Some("cc-a"),
    );
    for turn in 1..=3 {
        hook(&lib, "prompt", "cc-a");
        assert!(!asks(), "turn {turn}: nothing since the handoff");
    }

    // Its calls to nomd's tools are recorded in its database.
    hook_with(
        &lib,
        "pre-tool-use",
        "cc-a",
        serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1",
                           "tool_input": {"id": 1}}),
    );
    let db = d.join(".git").join("nomd").join("state.db");
    let query = |db: &Path, sql: &str| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        query(
            &db,
            "SELECT count(*) FROM tool_calls WHERE tool_use_id = 'tu-1'"
        ),
        1
    );
    // Made from the project's worktree (#454): what it writes takes the
    // project's branch, not the nested repository's.
    let call_dir: String = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT dir FROM tool_calls WHERE tool_use_id = 'tu-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(Path::new(&call_dir), d);

    // A session that starts inside the nested repository: no database.
    let out = hook(&lib, "session-start", "cc-in");
    assert!(out.contains("no nomd database yet"), "{out}");
    // With one of its own, a session that starts there uses it; the
    // project's session stays in the project's.
    ok(&lib, &["init"]);
    let lib_db = lib.join(".git").join("nomd").join("state.db");
    hook(&lib, "session-start", "cc-in");
    hook(&lib, "prompt", "cc-a");
    let in_lib = "SELECT count(*) FROM sessions WHERE external_id = 'cc-in'";
    assert_eq!(query(&lib_db, in_lib), 1);
    assert_eq!(query(&db, in_lib), 0);
    let a = "SELECT count(*) FROM sessions WHERE external_id = 'cc-a'";
    assert_eq!(query(&lib_db, a), 0);

    // Its end, still in the nested repository, ends it.
    hook(&lib, "session-end", "cc-a");
    assert_eq!(
        query(
            &db,
            "SELECT count(*) FROM sessions WHERE external_id = 'cc-a' AND ended_at IS NOT NULL"
        ),
        1
    );
}

/// #449: the start after a compaction marks it in every database it may
/// work in before it opens any. Here a session of the project that went
/// into a repository nested in it (a clone in vendor/) is compacted while
/// another process holds the project's database whole, past the busy
/// timeout, so that its start cannot even ask it whether it knows the
/// session: it fails, naming it, rather than finding no database or
/// working in the nested one's own (#455). The project's database has the
/// mark all the same, and the session's next hook there opens its
/// window, once. A session that starts there meanwhile is new: it works
/// in the nested one's database without asking the project's.
#[test]
fn a_compaction_is_marked_in_every_database_before_any_is_read() {
    let tmp = repo();
    let d = tmp.path();
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    let db = d.join(".git").join("nomd").join("state.db");
    let epoch = || -> i64 {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row(
                "SELECT context_epoch FROM sessions WHERE external_id = 'cc-a'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let marks = || -> usize {
        let dir = db.parent().unwrap().join("compactions").join("state.db");
        std::fs::read_dir(dir).map_or(0, Iterator::count)
    };
    let compact = serde_json::json!({"source": "compact"});
    hook(d, "session-start", "cc-a");

    // vendor/lib has no database: the start fails on the project's.
    let lock = hold_whole(&db);
    let out = hook_run(&lib, "session-start", "cc-a", compact.clone());
    drop(lock);
    fails_naming(&out, &db, 1);
    assert_eq!((epoch(), marks()), (0, 1));
    hook(&lib, "prompt", "cc-a");
    assert_eq!((epoch(), marks()), (1, 0));

    // With a database of its own, the start does not work in that one.
    ok(&lib, &["init"]);
    let lib_db = lib.join(".git").join("nomd").join("state.db");
    let knows = |session: &str| -> bool {
        rusqlite::Connection::open(&lib_db)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM sessions WHERE external_id = ?1",
                [session],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
            > 0
    };
    let lock = hold_whole(&db);
    let out = hook_run(&lib, "session-start", "cc-a", compact);
    fails_naming(&out, &db, 1);
    assert!(!knows("cc-a"));
    // A new session, a forked one too (#832), and its next message: the
    // nested one's, the project's never read.
    for source in ["startup", "clear", "fork"] {
        let session = format!("cc-new-{source}");
        let start = serde_json::json!({"source": source});
        hook_with(&lib, "session-start", &session, start);
        hook(&lib, "prompt", &session);
        assert!(knows(&session), "{source}");
    }
    drop(lock);
    assert_eq!((epoch(), marks()), (1, 1), "the project's waits");
    hook(d, "prompt", "cc-a");
    assert_eq!((epoch(), marks()), (2, 0));
}

/// #449: a session that started in a repository nested in the project,
/// with a database of its own (a clone in vendor/lib), went up to the
/// project (`cd ../..`) and was compacted there. From there its start
/// finds the project's database and those above, not the nested one's,
/// where the MCP server Claude Code started for it goes on working, and
/// its hooks if it goes back. The nested one's database was noted for the
/// session when its processes opened it, so the start marks it too: the
/// server's next call, which its PreToolUse hook recorded in the project's
/// database and not in the server's, opens the window there, and `todo`
/// brings the brief again instead of saying the conversation has it.
/// Once: the hooks back in vendor/lib open no other. After the next
/// compaction, the hooks back there are the first to get to it.
#[test]
fn a_compaction_after_leaving_a_nested_repository_reaches_its_database() {
    let tmp = repo();
    let d = tmp.path();
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    ok(&lib, &["init"]);
    ok(
        &lib,
        &["brief", "--set", "A vendored parser for config files."],
    );
    let db = d.join(".git").join("nomd").join("state.db");
    let lib_db = lib.join(".git").join("nomd").join("state.db");
    let epoch = |db: &Path| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row(
                "SELECT context_epoch FROM sessions WHERE external_id = 'cc-v'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let marks = |db: &Path| -> usize {
        let dir = db.parent().unwrap().join("compactions").join("state.db");
        std::fs::read_dir(dir).map_or(0, Iterator::count)
    };
    let brief = "A vendored parser";
    let has = "project: the brief, already in this conversation";
    let compact = serde_json::json!({"source": "compact"});

    // It starts in vendor/lib, and so does its MCP server.
    hook_with(
        &lib,
        "session-start",
        "cc-v",
        serde_json::json!({"source": "startup"}),
    );
    let mut mcp = Client::start(&lib, "cc-v");
    let todo = mcp.call_from(&lib, "cc-v", "tu-1", "todo", serde_json::json!({}));
    assert!(todo.contains(has), "given by the start: {todo}");

    // cd ../..: its hooks work in the project's database now.
    hook(d, "prompt", "cc-v");
    hook_with(d, "session-start", "cc-v", compact.clone());
    assert_eq!((epoch(&db), marks(&db)), (1, 0));
    assert_eq!((epoch(&lib_db), marks(&lib_db)), (0, 1), "marked there too");
    let todo = mcp.call_from(d, "cc-v", "tu-2", "todo", serde_json::json!({}));
    assert!(todo.contains(brief) && !todo.contains(has), "{todo}");
    assert_eq!((epoch(&lib_db), marks(&lib_db)), (1, 0));
    let todo = mcp.call_from(d, "cc-v", "tu-3", "todo", serde_json::json!({}));
    assert!(todo.contains(has), "once: {todo}");
    // cd vendor/lib: the window is open already.
    hook(&lib, "prompt", "cc-v");
    assert_eq!(epoch(&lib_db), 1);

    // Up again and compacted: back in vendor/lib, its hooks take it
    // first, and the server's call finds the window open.
    hook(d, "prompt", "cc-v");
    hook_with(d, "session-start", "cc-v", compact);
    assert_eq!((epoch(&db), epoch(&lib_db), marks(&lib_db)), (2, 1, 1));
    hook(&lib, "prompt", "cc-v");
    assert_eq!((epoch(&lib_db), marks(&lib_db)), (2, 0));
    let todo = mcp.call_from(&lib, "cc-v", "tu-4", "todo", serde_json::json!({}));
    assert!(todo.contains(brief) && !todo.contains(has), "{todo}");
    assert_eq!(epoch(&lib_db), 2);
    mcp.close();
}

/// #455: the nomd the agent of a session runs (`CLAUDE_CODE_SESSION_ID`)
/// inside a repository nested in the project, a clone in vendor/ or a
/// submodule, finds the database that knows its session, as its hooks do
/// (#261): with no database there it does not ask for `nomd init`, with
/// one of its own it does not write in it; what it writes takes the
/// project's branch, and its handoff is its session's. A person (no
/// variable), and a session no database above knows (one that started
/// inside), get the nested repository's database or are asked for `nomd
/// init` (#196). `--db` wins over the session. A path it gives is read
/// from where it runs; a project's database it cannot read fails it.
#[test]
fn the_agents_nomd_inside_a_nested_repository_finds_its_sessions_database() {
    let tmp = repo();
    let d = tmp.path();
    // On a branch of its own: a write that took it would show.
    let nested_repo = |dir: &Path| {
        std::fs::create_dir_all(dir).unwrap();
        new_repo(dir, "trunk");
        commit(dir, "l.txt");
    };
    // A clone in vendor/, out of the project's commits.
    let clone = d.join("vendor").join("lib");
    nested_repo(&clone);
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    // A submodule.
    let side = tempfile::tempdir().unwrap();
    let origin = side.path().join("lib");
    nested_repo(&origin);
    git(
        d,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            origin.to_str().unwrap(),
            "sub",
        ],
    );
    git(d, &["commit", "-qm", "add sub"]);
    let sub = d.join("sub");

    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let db = d.join(".git").join("nomd").join("state.db");
    let titles = |dir: &Path| ok(dir, &["ls"]);
    let asks_init = |out: Output| {
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && err.contains("nomd init"), "{err}");
    };
    for (name, nested, own) in [
        (
            "clone",
            &clone,
            clone.join(".git").join("nomd").join("state.db"),
        ),
        ("submodule", &sub, d.join(".git/modules/sub/nomd/state.db")),
    ] {
        // No database of its own.
        asks_init(run(nested, &["ls"]));
        asks_init(run_as(
            nested,
            &["ls"],
            Some(format!("cc-new-{name}").as_str()),
        ));
        let title = format!("cc-a in the {name}, no database there");
        ok_as(nested, &["add", &title], Some("cc-a"));
        assert!(titles(d).contains(&title), "{name}");

        // With one of its own.
        ok(nested, &["init"]);
        assert!(own.is_file(), "{name}");
        let title = format!("cc-a in the {name}, with a database of its own");
        ok_as(nested, &["add", &title], Some("cc-a"));
        assert!(titles(d).contains(&title), "{name}");
        assert!(!titles(nested).contains(&title), "{name}");
        let person = format!("A person in the {name}");
        ok(nested, &["add", &person]);
        assert!(titles(nested).contains(&person), "{name}");
        assert!(!titles(d).contains(&person), "{name}");
        // A session that started inside it: its database knows it.
        let inside = format!("cc-in-{name}");
        hook(nested, "session-start", &inside);
        let title = format!("{inside} in the {name}");
        ok_as(nested, &["add", &title], Some(&inside));
        assert!(titles(nested).contains(&title), "{name}");
        assert!(!titles(d).contains(&title), "{name}");
        // --db over the session.
        let given = format!("cc-a in the {name}, given --db");
        let own_arg = own.to_str().unwrap();
        ok_as(nested, &["--db", own_arg, "add", &given], Some("cc-a"));
        assert!(titles(nested).contains(&given), "{name}");
        assert!(!titles(d).contains(&given), "{name}");
    }

    // Its handoff, from inside, is its session's.
    ok_as(
        &clone,
        &["handoff", "--summary", "from vendor/lib", "--next", "go on"],
        Some("cc-a"),
    );
    let conn = rusqlite::Connection::open(&db).unwrap();
    let query = |sql: &str| -> String { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(
        query("SELECT summary FROM sessions WHERE external_id = 'cc-a'"),
        "from vendor/lib"
    );
    // Its writes are its session's, on the project's branch.
    assert_eq!(
        query(
            "SELECT group_concat(DISTINCT coalesce(e.branch, '-')) FROM events e
               JOIN sessions s ON s.id = e.session_id
              WHERE s.external_id = 'cc-a' AND e.target_type = 'item'"
        ),
        "main"
    );
    assert_eq!(
        query(
            "SELECT CAST(count(*) AS TEXT) FROM events e
               JOIN sessions s ON s.id = e.session_id
              WHERE s.external_id = 'cc-a' AND e.target_type = 'item'
                AND e.action = 'create'"
        ),
        "4"
    );
    drop(conn);

    // A file it imports by a path given from inside: read from there,
    // recorded by its path from the project's root, in the project's
    // database.
    std::fs::write(clone.join("TODO.md"), "- [ ] Imported from inside\n").unwrap();
    let applied = ok_as(&clone, &["import-md", "TODO.md", "--apply"], Some("cc-a"));
    assert!(
        applied.contains("vendor/lib/TODO.md (List(Task))") && applied.contains("1 item(s)"),
        "{applied}"
    );
    assert!(!titles(&clone).contains("Imported from inside"));
    let imported = titles(d)
        .lines()
        .find(|l| l.contains("Imported from inside"))
        .and_then(|l| l.split_whitespace().next())
        .map(|id| id.trim_start_matches('#').to_owned())
        .unwrap();
    let show = ok(d, &["show", &imported]);
    assert!(show.contains("file: vendor/lib/TODO.md"), "{show}");

    // The project's database cannot be read (#455): busy past its
    // timeout, then not a database at all. It may be the session's, so
    // the agent's nomd fails, naming it, instead of writing in the nested
    // repository's database or asking for `nomd init` where there is
    // none. A person, and a session that started inside, read nothing
    // above.
    let fresh = d.join("vendor").join("fresh");
    nested_repo(&fresh);
    let lock = hold_whole(&db);
    fails_naming(
        &run_as(&clone, &["add", "while held"], Some("cc-a")),
        &db,
        1,
    );
    drop(lock);
    std::fs::rename(&db, db.with_extension("saved")).unwrap();
    std::fs::write(&db, vec![b'x'; 4096]).unwrap();
    for dir in [&clone, &sub, &fresh] {
        fails_naming(&run_as(dir, &["add", "unreadable"], Some("cc-a")), &db, 1);
    }
    // Its hooks too: the message is blocked, the call to a tool is not.
    let message = serde_json::json!({"prompt": "go on"});
    fails_naming(&hook_run(&clone, "prompt", "cc-a", message), &db, 2);
    let call = serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-9"});
    fails_naming(&hook_run(&clone, "pre-tool-use", "cc-a", call), &db, 1);
    for dir in [&clone, &sub] {
        let titles = titles(dir);
        assert!(!titles.contains("while held") && !titles.contains("unreadable"));
    }
    asks_init(run(&fresh, &["ls"]));
    ok_as(&clone, &["ls"], Some("cc-in-clone"));
}

/// #455: the folder of the project's database cannot be read, so nothing
/// can tell whether the database is there: it may be the session's. The
/// nomd the agent runs inside a repository nested in the project fails,
/// naming it, instead of asking for `nomd init` (no database in the nested
/// one) or writing in the nested one's own; so do the hooks (the message
/// blocked with 2, the call to a tool not, 1). A person there, and a
/// session that started inside, which the nested one's database knows,
/// never get that far. Readable again, the session is back in the
/// project's database. Not as root, whom no permission stops (`Denied`).
#[test]
fn a_folder_on_the_way_that_cannot_be_read_stops_the_search() {
    let tmp = repo();
    let d = tmp.path();
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    git(&lib, &["init", "-q", "-b", "trunk"]);
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let folder = d.join(".git").join("nomd");
    let db = folder.join("state.db");
    let Some(denied) = Denied::new(&folder, &db) else {
        return;
    };
    let asks_init = |out: Output| {
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && err.contains("nomd init"), "{err}");
    };
    let message = serde_json::json!({"prompt": "go on"});
    let call = serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1"});
    let all_fail = || {
        fails_naming(&run_as(&lib, &["add", "hidden"], Some("cc-a")), &db, 1);
        fails_naming(&hook_run(&lib, "prompt", "cc-a", message.clone()), &db, 2);
        fails_naming(
            &hook_run(&lib, "pre-tool-use", "cc-a", call.clone()),
            &db,
            1,
        );
    };

    // No database in the nested repository.
    all_fail();
    asks_init(run(&lib, &["ls"]));

    // One of its own.
    ok(&lib, &["init"]);
    all_fail();
    assert!(!ok(&lib, &["ls"]).contains("hidden"));
    let startup = serde_json::json!({"source": "startup"});
    hook_with(&lib, "session-start", "cc-in", startup);
    ok_as(&lib, &["add", "Started inside"], Some("cc-in"));
    assert!(ok(&lib, &["ls"]).contains("Started inside"));

    drop(denied);
    ok_as(&lib, &["add", "Back in the project"], Some("cc-a"));
    assert!(ok(d, &["ls"]).contains("Back in the project"));
}

/// #455: a `.nomd` below the root of the project (a subfolder with a
/// database of its own, made before the project was a repository or
/// copied into it) that cannot be read comes after the project's database
/// in git (#299), read with git or from the `.git` entries: the nomd the
/// agent runs there, the message's hook and the one before a call to a
/// tool, which reads the entries instead of asking git (#202), all work
/// in the project's database, which knows the session, and so does a
/// person there, whose `nomd init` finds it initialized. Without the
/// project's database the `.nomd` may be the one, and they fail naming
/// it, `nomd init` too. The same with a `.git` in the subfolder that git
/// goes past, to the project (an empty one, a copy with its `HEAD` and
/// nothing else): a plain folder, with git and from the `.git` entries.
/// Not as root (`Denied`).
#[test]
fn a_nomd_that_cannot_be_read_below_the_database_in_git_does_not_hide_it() {
    let tmp = repo();
    let d = tmp.path();
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let tools = d.join("tools");
    let folder = tools.join(".nomd");
    let below = folder.join("state.db");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&below, "").unwrap();
    let Some(denied) = Denied::new(&folder, &below) else {
        return;
    };
    let call = |id: &str| serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": id});
    let db = d.join(".git").join("nomd").join("state.db");
    let dot_git = tools.join(".git");

    for (case, git_entry) in [
        ("no .git", None),
        ("empty", Some(None)),
        ("HEAD", Some(Some("ref: refs/heads/main\n"))),
    ] {
        if let Some(head) = git_entry {
            std::fs::create_dir(&dot_git).unwrap();
            if let Some(head) = head {
                std::fs::write(dot_git.join("HEAD"), head).unwrap();
            }
        }
        let session = format!("The session in tools, {case}");
        let person = format!("A person in tools, {case}");
        ok_as(&tools, &["add", &session], Some("cc-a"));
        hook(&tools, "prompt", "cc-a");
        hook_with(&tools, "pre-tool-use", "cc-a", call(&format!("tu-{case}")));
        ok(&tools, &["add", &person]);
        let init = ok(&tools, &["init"]);
        assert!(init.contains("already initialized"), "{case}: {init}");
        let titles = ok(d, &["ls"]);
        assert!(titles.contains(&session), "{case}: {titles}");
        assert!(titles.contains(&person), "{case}: {titles}");

        std::fs::rename(&db, db.with_extension("saved")).unwrap();
        fails_naming(&run_as(&tools, &["ls"], Some("cc-a")), &below, 1);
        fails_naming(&run(&tools, &["ls"]), &below, 1);
        fails_naming(
            &hook_run(
                &tools,
                "pre-tool-use",
                "cc-a",
                call(&format!("tu-{case}, none")),
            ),
            &below,
            1,
        );
        fails_naming(&run(&tools, &["init"]), &below, 1);
        std::fs::rename(db.with_extension("saved"), &db).unwrap();
        let _ = std::fs::remove_dir_all(&dot_git);
    }
    drop(denied);
}

/// #455: a `.git` entry on the way up that cannot be read may be a
/// repository's, whose database comes before every one above it. Here a
/// repository nested in the project (a clone in vendor/) has a database
/// of its own, and its `.git` folder cannot be read: git goes past it, to
/// the project, or to no repository when the project is a folder outside
/// git, where it used to give the `.nomd` above. The database above, which
/// knows the session, is not taken for the nested one's: the nomd the
/// agent runs there and its hooks fail naming the nested one's `.git`
/// (the message blocked with 2, the call to a tool not, 1), and so does a
/// person there, who would get the project's, and so does `nomd init`
/// there, which would open the project's (where git says the folder is)
/// and call it initialized. Readable again, the session is back in the
/// project's database and the person in the nested one's, which `nomd
/// init` finds initialized. Not as root (`Denied`).
#[test]
fn a_git_entry_that_cannot_be_read_comes_before_the_databases_above() {
    let in_git = repo();
    let outside = tempfile::tempdir().unwrap();
    ok(outside.path(), &["init"]);
    for (d, session) in [(in_git.path(), "cc-a"), (outside.path(), "cc-o")] {
        hook(d, "session-start", session);
        hook(d, "prompt", session);
        let lib = d.join("vendor").join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        if d == in_git.path() {
            std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
        }
        git(&lib, &["init", "-q", "-b", "trunk"]);
        ok(&lib, &["init"]);
        let dot_git = lib.join(".git");
        let lib_db = dot_git.join("nomd").join("state.db");
        let Some(denied) = Denied::new(&dot_git, &lib_db) else {
            return;
        };
        let message = serde_json::json!({"prompt": "go on"});
        let call = serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1"});
        fails_naming(
            &run_as(&lib, &["add", "hidden"], Some(session)),
            &dot_git,
            1,
        );
        fails_naming(&hook_run(&lib, "prompt", session, message), &dot_git, 2);
        fails_naming(&hook_run(&lib, "pre-tool-use", session, call), &dot_git, 1);
        fails_naming(&run(&lib, &["add", "A person, hidden"]), &dot_git, 1);
        fails_naming(&run(&lib, &["init"]), &dot_git, 1);
        drop(denied);
        let init = ok(&lib, &["init"]);
        assert!(init.contains("already initialized"), "{init}");

        ok_as(&lib, &["add", "Back in the project"], Some(session));
        ok(&lib, &["add", "A person in vendor/lib"]);
        let project = ok(d, &["ls"]);
        let nested = ok(&lib, &["ls"]);
        assert!(project.contains("Back in the project"), "{project}");
        assert!(!project.contains("A person") && !project.contains("hidden"));
        assert!(nested.contains("A person in vendor/lib"), "{nested}");
        assert!(!nested.contains("Back in the project") && !nested.contains("hidden"));
    }
}

/// #455: a repository nested in the project whose objects git keeps
/// elsewhere (made by `git init` with `GIT_OBJECT_DIRECTORY` set, which
/// leaves its `.git` with no `objects` folder) is one for git while the
/// variable is set and names a folder that is there: git looks at that
/// one in the place of `objects` (`is_git_directory` in its `setup.c`).
/// With the variable, the nomd run there and the hook before a call to a
/// tool, which reads the `.git` entries instead of asking git (#202), take
/// it for one alike: a session that started there, which its database
/// knows, works in that database, its calls recorded there, and so does a
/// person there; the project's session stays in the project's. Without
/// it, git goes past that `.git`, to the project, and so do they. With
/// `GIT_DIR` at it, from the project's root, git looks for no repository,
/// and that hook asks git (`location::git_set_by_env`): it is the
/// folder's for both. The variables go to each command of the test, never
/// to the process that runs them.
#[test]
fn a_repository_with_its_objects_elsewhere_is_one_for_the_cli_and_the_hooks() {
    let tmp = repo();
    let d = tmp.path();
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let objects = tempfile::tempdir().unwrap();
    let env: GitEnv = &[("GIT_OBJECT_DIRECTORY", objects.path())];
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    let git_in = |dir: &Path, env: GitEnv<'_>, args: &[&str]| {
        let out = git_cmd()
            .envs(env.iter().copied())
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    git_in(&lib, env, &["init", "-q", "-b", "trunk"]);
    git_in(&lib, env, &["config", "user.name", "t"]);
    git_in(&lib, env, &["config", "user.email", "t@example.invalid"]);
    git_in(&lib, env, &["commit", "-q", "--allow-empty", "-m", "l"]);
    assert!(lib.join(".git").join("HEAD").is_file());
    assert!(!lib.join(".git").join("objects").exists());
    // Git's word, with the variable and without it.
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    let top = |dir: &Path, env: GitEnv<'_>| {
        canonical(Path::new(
            git_in(dir, env, &["rev-parse", "--show-toplevel"]).trim(),
        ))
    };
    assert_eq!(top(&lib, env), canonical(&lib));
    assert_eq!(top(&lib, &[]), canonical(d));

    ok_env(&lib, &["init"], None, env);
    let lib_db = lib.join(".git").join("nomd").join("state.db");
    let db = d.join(".git").join("nomd").join("state.db");
    assert!(lib_db.is_file());
    let startup = serde_json::json!({"source": "startup"});
    hook_env(&lib, "session-start", "cc-in", startup, env);
    ok_env(&lib, &["add", "cc-in, by its nomd"], Some("cc-in"), env);
    ok_env(&lib, &["add", "A person in vendor/lib"], None, env);
    ok_env(
        &lib,
        &["add", "cc-a, by its nomd in vendor/lib"],
        Some("cc-a"),
        env,
    );
    let call = |id: &str| {
        serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": id,
                           "tool_input": {"id": 1}})
    };
    hook_env(&lib, "pre-tool-use", "cc-in", call("tu-in"), env);
    hook_env(&lib, "pre-tool-use", "cc-a", call("tu-a"), env);
    let calls = |db: &Path, id: &str| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM tool_calls WHERE tool_use_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!((calls(&lib_db, "tu-in"), calls(&db, "tu-in")), (1, 0));
    assert_eq!((calls(&lib_db, "tu-a"), calls(&db, "tu-a")), (0, 1));
    let nested = ok_env(&lib, &["ls"], None, env);
    let project = ok(d, &["ls"]);
    for title in ["cc-in, by its nomd", "A person in vendor/lib"] {
        assert!(
            nested.contains(title) && !project.contains(title),
            "{title}"
        );
    }
    let title = "cc-a, by its nomd in vendor/lib";
    assert!(project.contains(title) && !nested.contains(title));

    // Without it, a plain folder in the project, for git and for nomd.
    let person = ok(&lib, &["ls"]);
    assert!(
        person.contains(title) && !person.contains("A person"),
        "{person}"
    );
    hook_with(&lib, "pre-tool-use", "cc-a", call("tu-a, without"));
    assert_eq!(
        (calls(&lib_db, "tu-a, without"), calls(&db, "tu-a, without")),
        (0, 1)
    );

    // `GIT_DIR` at its `.git`, from the project's root: git looks for no
    // repository, that one is the folder's, which the `.git` entries do
    // not say; the hook before a call to a tool asks git, as the nomd run
    // there does, and both work in its database.
    let lib_git = lib.join(".git");
    let explicit: GitEnv = &[
        ("GIT_DIR", &lib_git),
        ("GIT_OBJECT_DIRECTORY", objects.path()),
    ];
    assert_eq!(top(d, explicit), canonical(d));
    let person = ok_env(d, &["ls"], None, explicit);
    assert!(person.contains("A person in vendor/lib"), "{person}");
    hook_env(d, "pre-tool-use", "cc-in", call("tu-in, GIT_DIR"), explicit);
    assert_eq!(
        (
            calls(&lib_db, "tu-in, GIT_DIR"),
            calls(&db, "tu-in, GIT_DIR")
        ),
        (1, 0)
    );
}

/// #290: a repository never initialized, below a folder with a database
/// of its own (`nomd init` run outside git, in a folder of projects): its
/// commands ask for `nomd init` instead of writing in the folder's
/// database, and a session that starts in it gets the warning of a
/// missing database, not the folder's brief. A session that started in
/// the folder and went into the repository keeps the folder's (#261).
/// Its own `nomd init` makes its database in git.
#[test]
fn a_repository_without_a_database_does_not_use_one_above_it() {
    let tmp = tempfile::tempdir().unwrap();
    let outer = tmp.path();
    ok(outer, &["init"]);
    ok(outer, &["brief", "--set", "Brief of the folder above"]);
    let outer_db = outer.join(".nomd").join("state.db");
    assert!(outer_db.is_file());
    let app = outer.join("app");
    let src = app.join("src");
    std::fs::create_dir_all(&src).unwrap();
    new_repo(&app, "main");
    commit(&app, "a.txt");

    for dir in [&app, &src] {
        let out = run(dir, &["add", "Inside the repository"]);
        assert!(!out.status.success(), "written above from {dir:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("nomd init"), "{err}");
    }
    let out = hook(&app, "session-start", "cc-app");
    assert!(out.contains("no nomd database yet"), "{out}");
    assert!(!out.contains("Brief of the folder above"), "{out}");
    let out = hook(&src, "prompt", "cc-app");
    assert!(out.contains("no nomd database yet"), "{out}");

    // Nothing of the repository's in the folder's database.
    assert!(!ok(outer, &["ls", "--all"]).contains("Inside the repository"));
    let count = |db: &Path, sql: &str| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    };
    let app_session = "SELECT count(*) FROM sessions WHERE external_id = 'cc-app'";
    assert_eq!(count(&outer_db, app_session), 0);
    assert!(!ok(outer, &["branch", "ls"]).contains("main"));

    // The folder's session, gone into the repository, keeps its database.
    hook(outer, "session-start", "cc-out");
    let out = hook(&app, "prompt", "cc-out");
    assert!(!out.contains("nomd init"), "{out}");

    // Its own init is not refused for the folder's database.
    ok(&app, &["init"]);
    let app_db = app.join(".git").join("nomd").join("state.db");
    assert!(app_db.is_file());
    ok(&src, &["add", "Inside the repository"]);
    assert!(ok(&app, &["ls"]).contains("Inside the repository"));
    assert!(!ok(outer, &["ls", "--all"]).contains("Inside the repository"));
}

/// #194, #290: a database made before `git init` (`.nomd/state.db` at the
/// root) is the repository's: found from a subfolder and from every worktree,
/// inside the main one (`.claude/worktrees/`) or beside it, by the hooks too
/// (#299), and `nomd init` in a worktree does not make a second one in git. A
/// repository nested in it is not the project's (#196): a session that starts
/// there has no database, one that went into it keeps the project's (#261).
#[test]
fn a_database_made_before_git_init_serves_every_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("proj");
    std::fs::create_dir(&d).unwrap();
    ok(&d, &["init"]);
    ok(&d, &["add", "Before git"]);
    new_repo(&d, "main");
    std::fs::write(d.join(".gitignore"), ".nomd/\n.claude/\n").unwrap();
    commit(&d, "a.txt");
    let sub = d.join("src");
    std::fs::create_dir(&sub).unwrap();
    assert!(ok(&sub, &["ls"]).contains("Before git"));

    let inside = d.join(".claude").join("worktrees").join("w");
    let beside = tmp.path().join("proj-feat");
    for (wt, branch) in [(&inside, "w"), (&beside, "feat")] {
        add_worktree(&d, branch, wt);
        assert!(ok(wt, &["ls"]).contains("Before git"), "from {wt:?}");
        let out = run(wt, &["init"]);
        assert!(!out.status.success(), "a second database from {wt:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("already has a database"), "{err}");
    }
    assert!(!d.join(".git").join("nomd").exists());

    // A call to the MCP from the worktree inside it is made there, as a
    // command run there (#454, #299): what it writes takes the worktree's
    // branch, not the main one's.
    hook(&inside, "session-start", "cc-w");
    hook_with(
        &inside,
        "pre-tool-use",
        "cc-w",
        serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-w",
                           "tool_input": {"id": 1}}),
    );
    let call_dir: String = rusqlite::Connection::open(d.join(".nomd").join("state.db"))
        .unwrap()
        .query_row(
            "SELECT dir FROM tool_calls WHERE tool_use_id = 'tu-w'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(Path::new(&call_dir), inside);

    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    new_repo(&lib, "main");
    commit(&lib, "l.txt");
    assert!(
        !run(&lib, &["ls"]).status.success(),
        "lib is not the project"
    );
    let out = hook(&lib, "session-start", "cc-lib");
    assert!(out.contains("no nomd database yet"), "{out}");
    hook(&d, "session-start", "cc-proj");
    let out = hook(&lib, "prompt", "cc-proj");
    assert!(!out.contains("nomd init"), "{out}");
}

/// #196: a submodule is a repository of its own: inside it nomd finds the
/// submodule's database (`.git/modules/<name>/nomd`), not the
/// superproject's; without one, a command asks for `nomd init` and the
/// hooks do nothing. `md scan` leaves the submodule's files to it. With a
/// sparse checkout, files out of the cone are not on disk: `md scan` does
/// not list them.
#[test]
fn submodules_and_sparse_checkout() {
    let tmp = repo();
    let d = tmp.path();
    let side = tempfile::tempdir().unwrap();
    let lib = side.path().join("lib");
    std::fs::create_dir(&lib).unwrap();
    new_repo(&lib, "main");
    std::fs::write(lib.join("NOTES.md"), "# Lib notes\n").unwrap();
    git(&lib, &["add", "-A"]);
    git(&lib, &["commit", "-qm", "lib"]);
    git(
        d,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            lib.to_str().unwrap(),
            "lib",
        ],
    );
    git(d, &["commit", "-qm", "add lib"]);
    let sub = d.join("lib");

    ok(d, &["add", "In the superproject"]); // #1
    let out = run(&sub, &["ls"]);
    assert!(!out.status.success(), "no database of its own yet");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("nomd init"), "{err}");
    hook(&sub, "session-start", "cc-sub");
    ok(&sub, &["init"]);
    assert!(d.join(".git/modules/lib/nomd/state.db").is_file());
    let listed = ok(&sub, &["ls"]);
    assert!(!listed.contains("In the superproject"), "{listed}");
    assert!(ok(d, &["ls"]).contains("In the superproject"));
    let plan = ok(d, &["md", "scan"]);
    assert!(!plan.contains("NOTES.md"), "the submodule's own: {plan}");

    // Sparse checkout: only `keep/` is on disk.
    for dir in ["keep", "away"] {
        std::fs::create_dir(d.join(dir)).unwrap();
        std::fs::write(d.join(dir).join("TODO.md"), "- [ ] x\n").unwrap();
    }
    git(d, &["add", "keep", "away"]);
    git(d, &["commit", "-qm", "docs"]);
    git(d, &["sparse-checkout", "set", "keep"]);
    assert!(!d.join("away/TODO.md").exists());
    let plan = ok(d, &["md", "scan"]);
    assert!(plan.contains("keep/TODO.md"), "{plan}");
    assert!(!plan.contains("away/TODO.md"), "{plan}");
}

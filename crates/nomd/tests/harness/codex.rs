//! Codex (#649): its hooks with its input, and what `nomd init --harness
//! codex` writes, completes and leaves in its files.

use super::*;

/// The base of every Codex hook's input, as its schemas give it
/// (`codex-rs/hooks/schema/generated`, rust-v0.178.0), with `more`: no
/// transcript (Codex's own format, and none while it is off).
fn codex(event: &str, session: &str, dir: &Path, more: Value) -> Value {
    let mut v = json!({
        "hook_event_name": event,
        "session_id": session,
        "transcript_path": null,
        "cwd": dir.to_str().unwrap(),
        "model": "gpt-5.2-codex",
        "permission_mode": "default",
    });
    v.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    v
}

/// #649: Codex's hooks with Codex's input. The start opens the context
/// window and a resume does not; `compact` opens a new one, as Claude
/// Code's does. A message brings its context; a subagent's, with its
/// `agent_id`, too, but it is not the session's last request. The MCP call
/// finds the record of the PreToolUse hook by Codex's `callId` in
/// `_meta`, and otherwise works in the session its `sessionId` names; and
/// SessionEnd ends the session.
#[test]
fn codexs_hooks_and_server_work_with_its_input() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(
        d,
        &[
            "Retry the upload on 503",
            "Split the parser module",
            "Rename the config loader",
            "Drop the old cache",
        ],
    );
    let session = "019b2f3c-5d6e-7f80-cx01";
    let cx = |event: &str, name: &str, more: Value| {
        hook(d, &db, Some("codex"), event, &codex(name, session, d, more))
    };
    let guide = "memory lives in the nomd database";
    let start = cx(
        "session-start",
        "SessionStart",
        json!({"source": "startup"}),
    );
    assert!(context(&start).contains(guide), "{start}");
    let resume = cx("session-start", "SessionStart", json!({"source": "resume"}));
    assert!(!context(&resume).contains(guide), "{resume}");
    let compact = cx(
        "session-start",
        "SessionStart",
        json!({"source": "compact"}),
    );
    assert!(context(&compact).contains(guide), "{compact}");

    let prompt = cx(
        "prompt",
        "UserPromptSubmit",
        json!({"turn_id": "t1", "prompt": "what is left in #1?"}),
    );
    assert!(
        context(&prompt).contains("Retry the upload on 503"),
        "{prompt}"
    );
    let sub = json!({"agent_id": "019b2f3c-sub1", "agent_type": "worker"});
    let started = cx("subagent-start", "SubagentStart", sub.clone());
    assert!(context(&started).contains("nomd"), "{started}");
    let mut asked = sub.clone();
    asked["turn_id"] = json!("t2");
    asked["prompt"] = json!("look at #2 only");
    let sub_prompt = cx("prompt", "UserPromptSubmit", asked);
    assert!(
        context(&sub_prompt).contains("Split the parser module"),
        "{sub_prompt}"
    );
    let store = open(&db);
    assert_eq!(
        store.draft(1).unwrap().last_prompt.as_deref(),
        Some("what is left in #1?")
    );
    drop(store);

    let pre = json!({"turn_id": "t3", "tool_name": "mcp__nomd__claim",
                     "tool_input": {"id": 3}, "tool_use_id": "call_Zx81"});
    assert_eq!(cx("pre-tool-use", "PreToolUse", pre), Value::Null);
    let mut by_sub = sub.clone();
    by_sub["tool_name"] = json!("mcp__nomd__claim");
    by_sub["tool_input"] = json!({"id": 4});
    by_sub["tool_use_id"] = json!("call_Sub4");
    cx("pre-tool-use", "PreToolUse", by_sub);

    let (mut server, _) = Client::start(d, &db, &["--harness", "codex"], &[]);
    let turn = json!({"session_id": session, "turn_id": "t3", "sandbox": "workspace-write"});
    for (item, meta, holder) in [
        // The hook's record, by Codex's call id.
        (
            3,
            json!({"callId": "call_Zx81", "threadId": session, "x-codex-turn-metadata": turn}),
            "session-1",
        ),
        (
            4,
            json!({"callId": "call_Sub4", "sessionId": session, "threadId": "019b2f3c-sub1"}),
            "session-1/019b2f3c-sub1",
        ),
        // No record: the session `sessionId` names.
        (
            1,
            json!({"callId": "call_none", "sessionId": session}),
            "session-1",
        ),
        // Claude Code's key is not where Codex puts the call's id; the
        // conversation `sessionId` names, which no hook opened, is opened.
        (
            2,
            json!({"claudecode/toolUseId": "call_Zx81", "sessionId": "019b-other"}),
            "session-2",
        ),
    ] {
        let text = server.call("claim", json!({"id": item}), meta.clone());
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{meta}: {text}"
        );
    }
    server.close();

    let stop = cx(
        "stop",
        "Stop",
        json!({"turn_id": "t3", "stop_hook_active": false, "last_assistant_message": "done"}),
    );
    assert_eq!(stop["decision"], "block", "{stop}");
    cx("session-end", "SessionEnd", json!({"reason": "other"}));
    let rows = session_rows(&db);
    assert_eq!(rows[0].1.as_deref(), Some(session));
    assert!(rows[0].2, "ended: {rows:?}");
    assert_eq!(rows[0].3.as_deref(), Some("codex"));
}

/// Review of f1a6e3e (#649): Codex kills its SessionEnd hook at 3 s, a
/// limit for all its work. With another connection holding the database's
/// write lock the whole time, the hook gives up within it, saying why, and
/// leaves the session open for the next start's `verify`: once open, its
/// first write waited SQLite's busy timeout (5 s), and Codex would have
/// killed it with nothing said. Once the lock is let go, the hook ends the
/// session. What a loaded machine takes to run a hook that waits for
/// nothing is not the hook's to give up on (#632, #731): it is measured,
/// with the lock let go, and left out; the fastest of a few tries counts.
#[test]
fn codexs_session_end_gives_up_before_codex_kills_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["Retry the upload on 503"]);
    let session = "019b2f3c-end";
    let start = codex("SessionStart", session, d, json!({"source": "startup"}));
    hook(d, &db, Some("codex"), "session-start", &start);
    let end = codex("SessionEnd", session, d, json!({"reason": "other"}));
    let holder = rusqlite::Connection::open(&db).unwrap();
    // Codex's limit (`codex::SESSION_END_TIMEOUT`).
    let limit = std::time::Duration::from_secs(3);
    let mut tries = Vec::new();
    for _ in 0..3 {
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let started = std::time::Instant::now();
        let out = run(
            d,
            &db,
            &["hook", "--harness", "codex", "session-end"],
            &end.to_string(),
            &[],
        );
        let took = started.elapsed();
        holder.execute_batch("ROLLBACK").unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{err}");
        assert!(err.contains("database is locked"), "{err}");
        assert!(!session_rows(&db)[0].2, "left open");
        if took < limit {
            tries.clear();
            break;
        }
        // The same hook, of a session with nothing to end.
        let other = codex("SessionEnd", "019b2f3c-none", d, json!({"reason": "other"}));
        let started = std::time::Instant::now();
        hook(d, &db, Some("codex"), "session-end", &other);
        let machine = started.elapsed();
        if took < limit + machine {
            tries.clear();
            break;
        }
        tries.push((took, machine));
    }
    assert!(tries.is_empty(), "past {limit:?}: {tries:?}");
    hook(d, &db, Some("codex"), "session-end", &end);
    assert!(session_rows(&db)[0].2, "ended");
}

/// #649: Codex's PreToolUse of `apply_patch`, its tool that edits files,
/// with Codex's input (`turn_id`, `model`, `transcript_path` null) and the
/// patch in `tool_input.command`, as Codex gives it: no shell command, so
/// it brings no rule, even one whose trigger a line of the patch names
/// (a context line, which begins with a space: read as a script, the
/// command itself), and it neither blocks nor fails. nomd's hooks do not
/// ask for it (their matchers are nomd's tools and `Bash`); a hook of the
/// user's for every tool would send it. The same line run by Codex's
/// `Bash` brings the rule.
#[test]
fn codexs_apply_patch_runs_no_rule_of_the_shell() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    ok(
        d,
        &db,
        &[
            "rule",
            "add",
            "Tag only from main",
            "--when-cmd",
            "git tag*",
        ],
        &[],
    );
    let session = "019b2f3c-patch";
    let cx = |event: &str, name: &str, more: Value| {
        hook(d, &db, Some("codex"), event, &codex(name, session, d, more))
    };
    cx(
        "session-start",
        "SessionStart",
        json!({"source": "startup"}),
    );
    let patch = "*** Begin Patch\n*** Update File: release.ps1\n@@\n git tag v1.2\n+git push \
                 --tags\n*** End Patch\n";
    let edit = cx(
        "pre-tool-use",
        "PreToolUse",
        json!({"turn_id": "t1", "tool_name": "apply_patch",
               "tool_input": {"command": patch}, "tool_use_id": "call_patch1"}),
    );
    assert_eq!(edit, Value::Null);
    let shell = cx(
        "pre-tool-use",
        "PreToolUse",
        json!({"turn_id": "t1", "tool_name": "Bash",
               "tool_input": {"command": "git tag v1.2"}, "tool_use_id": "call_bash1"}),
    );
    assert!(context(&shell).contains("Tag only from main"), "{shell}");
}

/// #649: Codex's start stays under what Codex passes on whole, in its
/// measure: bytes of UTF-8 (a quarter of them its tokens). Rules in
/// accented Portuguese and Chinese fill Claude Code's start in characters
/// past Codex's 10,000 bytes; Codex's start leaves out more of them, and
/// says so with Codex's limit.
#[test]
fn codexs_start_is_cut_to_codexs_limit() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    let mut store = open(&db);
    let long = "Regra em português: ação, atenção, código, não, você. 規則的文字很長。".repeat(12);
    for n in 0..16 {
        store
            .create_rule("project", &format!("Rule {n}: {long}"), true)
            .unwrap();
    }
    drop(store);
    let start = |harness, session| {
        let input = json!({"session_id": session, "cwd": d.to_str().unwrap(), "source": "startup"});
        context(&hook(d, &db, harness, "session-start", &input)).to_owned()
    };
    let claude = start(None, "cc-big");
    let codex = start(Some("codex"), "cx-big");
    let limit = nomd_core::context::START_CHARS;
    assert!(claude.encode_utf16().count() <= limit);
    assert!(claude.len() > 10_000, "{} bytes", claude.len());
    assert!(codex.len() <= limit, "{} bytes", codex.len());
    assert!(
        codex.contains("under the 2,500 tokens Codex passes on in full"),
        "{codex}"
    );
    assert!(codex.contains("list_rules has them"), "{codex}");
    assert!(
        codex.matches("Rule ").count() < claude.matches("Rule ").count(),
        "{codex}"
    );
}

/// #649: on Windows Codex runs its `Bash` tool's commands with PowerShell,
/// and the rules read them so: a here-document is Bash's, and in
/// PowerShell the line in it is a command. Claude Code's Bash is Bash.
#[test]
fn codexs_bash_is_read_as_the_shell_that_runs_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    ok(
        d,
        &db,
        &[
            "rule",
            "add",
            "Tag only from main",
            "--when-cmd",
            "git tag*",
        ],
        &[],
    );
    let command = "cat <<EOF\ngit tag v1.2\nEOF";
    for (n, (harness, tool, brings)) in [
        (None, "Bash", false),
        (None, "PowerShell", true),
        (Some("codex"), "Bash", cfg!(windows)),
        (Some("kimi"), "Bash", false),
    ]
    .into_iter()
    .enumerate()
    {
        let input = json!({"session_id": format!("sh-{n}"), "cwd": d.to_str().unwrap()});
        hook(d, &db, harness, "session-start", &input);
        let mut call = input.clone();
        call["tool_name"] = json!(tool);
        call["tool_input"] = json!({"command": command});
        let out = hook(d, &db, harness, "pre-tool-use", &call);
        assert_eq!(
            context(&out).contains("Tag only from main"),
            brings,
            "{harness:?} {tool}: {out}"
        );
    }
}

/// #649: `init --harness codex` writes Codex's hooks in `.codex/hooks.json`
/// and its MCP server in `.codex/config.toml`, merged into what is there:
/// the other hooks and fields, the TOML's comments, settings and servers
/// kept; a byte order mark, which Codex does not read, dropped. Run again,
/// it changes nothing; once a rule has a command trigger, it adds the hook
/// before `Bash`. With its hook there, Codex's server points to the guide.
/// A file it cannot merge into stops it with nothing made.
#[test]
fn init_writes_codexs_files_keeping_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let config_path = folder.join("config.toml");
    std::fs::write(
        &hooks_path,
        "\u{feff}{\"description\": \"the team's\", \"hooks\": {\"Stop\": [{\"hooks\": \
         [{\"type\": \"command\", \"command\": \"notify-send done\"}]}]}}",
    )
    .unwrap();
    let config = "# my settings\nmodel = \"gpt-5.2-codex\" # the fast one\n\n\
                  [mcp_servers.docs]\ncommand = \"docs-mcp\"\n";
    std::fs::write(&config_path, config).unwrap();

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    assert!(
        out.contains("Codex MCP server registered (nomd mcp --harness codex)"),
        "{out}"
    );
    assert!(out.contains("/hooks"), "{out}");
    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    assert!(!raw.starts_with('\u{feff}'), "{raw}");
    let hooks: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(hooks["description"], "the team's");
    let stop = hooks["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop.len(), 2, "{raw}");
    assert_eq!(stop[0]["hooks"][0]["command"], "notify-send done");
    assert_eq!(
        stop[1]["hooks"][0]["command"],
        "nomd hook --harness codex stop"
    );
    assert_eq!(
        hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"],
        "nomd hook --harness codex session-start"
    );
    assert_eq!(
        hooks["hooks"]["SessionStart"][0]["matcher"],
        "startup|resume|clear|compact|fork"
    );
    assert_eq!(hooks["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"], 3);
    assert_eq!(hooks["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert!(hooks["hooks"].get("PreCompact").is_none(), "{raw}");
    let toml = std::fs::read_to_string(&config_path).unwrap();
    assert!(toml.starts_with(config), "{toml}");
    assert!(
        toml.contains(
            "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\", \"--harness\", \"codex\"]\n"
        ),
        "{toml}"
    );
    assert!(toml.contains("\"NOMD_DB\""), "{toml}");

    // Again: nothing changes.
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(out.contains("Codex MCP server already registered"), "{out}");
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), toml);

    // A rule with a command trigger adds the hook before Bash (#708).
    let rule = |text: &str| {
        ok(
            d,
            &db,
            &["rule", "add", text, "--when-cmd", "git tag*"],
            &[],
        )
    };
    let note = rule("Tag only from main");
    assert!(
        note.contains("nomd added it: Codex (PreToolUse on Bash)") && note.contains("/hooks"),
        "{note}"
    );
    assert!(!note.contains("--hooks"), "{note}");
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    let hooks: Value =
        serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
    let pre = hooks["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[1]["matcher"], "Bash");
    let note = rule("Tag only after the tests");
    assert!(!note.contains("note:"), "{note}");

    // Its start hook there: the guide comes with the start, and Codex's
    // server points to it.
    let (server, info) = Client::start(d, &db, &["--harness", "codex"], &[]);
    let text = info["instructions"].as_str().unwrap();
    assert!(text.contains("opens every session"), "{text}");
    server.close();

    // Nothing made from files it cannot merge into.
    for (file, bad, why) in [
        (
            "config.toml",
            "mcp_servers = 1\n",
            "mcp_servers is not a table",
        ),
        ("config.toml", "model = \n", "is not valid TOML"),
        (
            "config.toml",
            "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\", \"--harness\", \"codex\"]\n\
             env_vars = \"NOMD_DB\"\n",
            "env_vars is not an array",
        ),
        (
            "hooks.json",
            "{\"hooks\": []}",
            "\"hooks\" is not a JSON object",
        ),
        ("hooks.json", "{\"hooks\":", "is not valid JSON"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let db = d.join("state.db");
        std::fs::create_dir_all(d.join(".codex")).unwrap();
        std::fs::write(d.join(".codex").join(file), bad).unwrap();
        let out = run(d, &db, &["init", "--harness", "codex"], "", &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{file}: {bad}");
        assert!(
            err.contains("nothing was changed") && err.contains(why),
            "{err}"
        );
        assert!(!db.exists(), "{err}");
        let other = if file == "hooks.json" {
            "config.toml"
        } else {
            "hooks.json"
        };
        assert!(!d.join(".codex").join(other).exists(), "{err}");
        assert_eq!(
            std::fs::read_to_string(d.join(".codex").join(file)).unwrap(),
            bad
        );
    }
}

/// Review of f1a6e3e (#649): what is there of nomd's in Codex's files is
/// completed, not taken as installed. Its start hook under `startup` alone
/// (Codex would not run it on resume nor after a compaction) gets a group
/// for the other sources nomd needs, the user's group, with nomd's hook and
/// its own beside it, staying as it was (review of 5ccdc59: nomd's hook
/// with its options); its server, written by hand without `env_vars`, gets
/// nomd's: in a project whose database only `NOMD_DB` names, the hooks find
/// it and the server, without the variable, would not. Then a run changes
/// nothing.
#[test]
fn init_puts_right_what_is_there_of_nomds_in_codexs_files() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let config_path = folder.join("config.toml");
    let theirs = json!({"matcher": "startup", "hooks": [
        {"type": "command", "command": "echo hi"},
        {"type": "command", "command": "nomd hook --harness codex session-start", "timeout": 9},
    ]});
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"SessionStart": [theirs.clone()]}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        &config_path,
        "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\", \"--harness\", \"codex\"]\n\
         env_vars = [\"MY_TOKEN\"] # mine\n",
    )
    .unwrap();

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    assert!(!out.contains("Codex hooks corrected"), "{out}");
    assert!(out.contains("added to its env_vars (NOMD_DB, "), "{out}");
    let hooks: Value =
        serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
    let start = hooks["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(start.len(), 2, "{start:?}");
    assert_eq!(start[0], theirs);
    assert_eq!(start[1]["matcher"], "resume|clear|compact|fork");
    assert_eq!(
        start[1]["hooks"][0]["command"],
        "nomd hook --harness codex session-start"
    );
    let toml = std::fs::read_to_string(&config_path).unwrap();
    assert!(
        toml.contains("env_vars = [\"MY_TOKEN\", \"NOMD_DB\", "),
        "{toml}"
    );
    assert!(toml.contains("# mine"), "{toml}");

    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(
        out.contains("Codex MCP server already registered:"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), toml);

    // Its start hook for every source: Codex's server points to the guide.
    // Under `startup` alone, as before init, it is not installed as init
    // installs it, and the server gives the whole guide.
    let instructions = || {
        let (server, info) = Client::start(d, &db, &["--harness", "codex"], &[]);
        let text = info["instructions"].as_str().unwrap().to_owned();
        server.close();
        text
    };
    assert!(instructions().contains("opens every session"));
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"SessionStart": [theirs]}}).to_string(),
    )
    .unwrap();
    assert!(instructions().contains("not in markdown files"));
}

/// Review of 5ccdc59 (#649): nomd's hook before tools under the user's
/// matcher `Bash|mcp__nomd__.*`, with an option of theirs, and no rule with
/// a command trigger: `init` kept only a group of nomd's tools, and a rule
/// made later did not reach Bash until `init` ran again. Now it is kept as
/// it is, with nothing added; a rule with a command trigger finds its hook
/// before Bash installed (no note), and `init` still changes nothing.
#[test]
fn init_keeps_a_codex_hook_the_user_gave_more_than_nomds() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let theirs = json!({"matcher": "Bash|mcp__nomd__.*", "hooks": [
        {"type": "command", "command": "nomd hook --harness codex pre-tool-use", "timeout": 9},
    ]});
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"PreToolUse": [theirs.clone()]}}).to_string(),
    )
    .unwrap();

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    let hooks: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(hooks["hooks"]["PreToolUse"], json!([theirs]), "{raw}");

    let note = ok(
        d,
        &db,
        &[
            "rule",
            "add",
            "Tag only from main",
            "--when-cmd",
            "git tag*",
        ],
        &[],
    );
    assert!(!note.contains("note:"), "{note}");
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
}

/// Review of 8739e19 (#649): nomd's SubagentStart hook under the user's
/// matchers of a few agent types, each with options of its own (`worker`
/// with timeout 9, `explorer` with 30), and a group of the user's after
/// them. `init` made one hook for every type of them, took out the other
/// and moved the user's group, whose hook Codex then took for a new one
/// (it keys a hook's trust by the indexes of its group and handler). Now
/// every group stays where it is, as it is, and one is added at the end
/// for every other type. Under a regular expression nomd cannot complete
/// (`work.*`), the SubagentStop is left as it is and `init` says so. Then
/// a run changes nothing.
#[test]
fn init_completes_codexs_subagent_hooks_without_moving_one() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let nomds = |event: &str, timeout: u64| {
        json!({"type": "command", "command": format!("nomd hook --harness codex {event}"),
               "timeout": timeout})
    };
    let start = json!([
        {"matcher": "worker", "hooks": [nomds("subagent-start", 9)]},
        {"matcher": "explorer", "hooks": [nomds("subagent-start", 30)]},
        {"matcher": "default", "hooks": [{"type": "command", "command": "echo mine"}]},
    ]);
    let stop = json!([{"matcher": "work.*", "hooks": [nomds("subagent-stop", 9)]}]);
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"SubagentStart": start, "SubagentStop": stop}}).to_string(),
    )
    .unwrap();

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    assert!(
        out.contains("note: nomd's SubagentStop hook in ")
            && !out.contains("nomd's SubagentStart hook in"),
        "{out}"
    );
    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    let hooks: Value = serde_json::from_str(&raw).unwrap();
    let groups = hooks["hooks"]["SubagentStart"].as_array().unwrap();
    assert_eq!(groups[..3], start.as_array().unwrap()[..], "{raw}");
    assert_eq!(groups.len(), 4, "{raw}");
    // Codex's reading of a matcher that is not a list of names.
    let others = regex::Regex::new(groups[3]["matcher"].as_str().unwrap()).unwrap();
    for t in ["default", "my-agent", "workers", "explore"] {
        assert!(others.is_match(t), "{t}");
    }
    assert!(!others.is_match("worker") && !others.is_match("explorer"));
    assert_eq!(
        groups[3]["hooks"][0]["command"],
        "nomd hook --harness codex subagent-start"
    );
    assert_eq!(hooks["hooks"]["SubagentStop"], stop, "{raw}");

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(out.contains("note: nomd's SubagentStop hook in "), "{out}");
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
}

/// Review of b6794c0 (#649): nomd's SubagentStart hook under the user's
/// `^(?:default|explorer|worker|my-.*)$`, which matches Codex's types and
/// the user's agents named `my-...`, not a custom agent `reviewer`: `init`
/// took it to run for every subagent, by four names it tried, and said
/// nothing. Now it says so, and leaves the group as it is: a group for the
/// others would run nomd's hook twice for some. The same when the group of
/// `reviewer` is taken out after `init` added the one for every other type.
#[test]
fn init_says_a_codex_subagent_hook_under_an_expression_it_cannot_tell() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let nomds = |event: &str| json!({"type": "command", "command": format!("nomd hook --harness codex {event}")});
    let review = "^(?:default|explorer|worker|my-.*)$";
    let start = json!([{"matcher": review, "hooks": [nomds("subagent-start")]}]);
    let stop = json!([{"matcher": "reviewer", "hooks": [nomds("subagent-stop")]}]);
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"SubagentStart": start, "SubagentStop": stop}}).to_string(),
    )
    .unwrap();
    let said = |out: &str, event: &str| out.contains(&format!("note: nomd's {event} hook in "));

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    assert!(said(&out, "SubagentStart"), "{out}");
    assert!(!said(&out, "SubagentStop"), "{out}");
    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    let mut hooks: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(hooks["hooks"]["SubagentStart"], start, "{raw}");
    let groups = hooks["hooks"]["SubagentStop"].as_array().unwrap();
    assert_eq!(groups.len(), 2, "{raw}");
    assert_eq!(groups[0], stop[0]);
    let others = regex::Regex::new(groups[1]["matcher"].as_str().unwrap()).unwrap();
    assert!(!others.is_match("reviewer") && others.is_match("worker"));

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(
        said(&out, "SubagentStart") && !said(&out, "SubagentStop"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);

    // The group of reviewer taken out: the one for every other type alone.
    hooks["hooks"]["SubagentStop"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    let raw = serde_json::to_string_pretty(&hooks).unwrap();
    std::fs::write(&hooks_path, &raw).unwrap();
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(said(&out, "SubagentStop"), "{out}");
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
}

//! Kimi Code (#650), ZCode (#652), OpenCode (#651) and DeepSeek Harness
//! (#656): the hooks, plugin or server each one has, with its input.

use super::*;

/// #650: in Kimi Code no SessionStart follows a compaction: PostCompact
/// opens the new context window, and the next message brings the start,
/// once. A fork is a new session opened as a resume (#787): it gets the
/// start whole, from SessionStart or, without it, from the message. A subagent's message brings the subagent's
/// guide, and its Stop and PostCompact are not the session's. The Stop hook
/// keeps the turn going the way Kimi Code reads. A project with no database
/// is none of nomd's: nothing is said there.
#[test]
fn kimi_codes_compaction_fork_and_stop() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["Retry the upload on 503"]);
    let guide = "memory lives in the nomd database";
    let k = |session: &str, event: &str, name: &str, more: Value| {
        hook(d, &db, Some("kimi"), event, &kimi(name, session, d, more))
    };
    let say = |session: &str, more: Value| {
        let mut input = json!({"prompt": [{"type": "text", "text": "what is left in #1?"}],
                               "is_steer": false});
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        k(session, "prompt", "UserPromptSubmit", input)
    };
    let start = k(
        "k-1",
        "session-start",
        "SessionStart",
        json!({"source": "startup"}),
    );
    assert!(context(&start).contains(guide), "{start}");
    let first = say("k-1", json!({}));
    assert!(!context(&first).contains(guide), "{first}");
    assert!(context(&first).contains("Retry the upload"), "{first}");

    // A subagent's compaction leaves the session's window as it is.
    let sub = json!({"agent_id": "sub-1", "trigger": "auto"});
    assert_eq!(k("k-1", "post-compact", "PostCompact", sub), Value::Null);
    assert!(!context(&say("k-1", json!({}))).contains(guide));

    let compact = json!({"trigger": "auto", "estimated_token_count": 9});
    assert_eq!(
        k("k-1", "post-compact", "PostCompact", compact),
        Value::Null
    );
    let after = say("k-1", json!({}));
    assert!(context(&after).contains(guide), "{after}");
    assert!(context(&after).contains("Retry the upload"), "{after}");
    assert!(!context(&say("k-1", json!({}))).contains(guide));

    let by_sub = say("k-1", json!({"agent_id": "sub-1"}));
    assert!(context(&by_sub).contains("You are a subagent"), "{by_sub}");
    let again = say("k-1", json!({"agent_id": "sub-1"}));
    assert!(!context(&again).contains("You are a subagent"), "{again}");

    // Work of the session's, with no handoff yet.
    ok(
        d,
        &db,
        &["add", "Log each retry"],
        &[("KIMI_CODE_SESSION_ID", "k-1")],
    );
    let stop = |more: Value| k("k-1", "stop", "Stop", more);
    assert_eq!(
        stop(json!({"agent_id": "sub-1", "stop_hook_active": false})),
        Value::Null
    );
    let asked = stop(json!({"stop_hook_active": false}));
    let out = &asked["hookSpecificOutput"];
    assert_eq!(out["permissionDecision"], "deny", "{asked}");
    assert!(
        out["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .contains("record_session"),
        "{asked}"
    );
    assert!(asked.get("decision").is_none(), "{asked}");

    // A fork: a new session, opened as a resume.
    let fork = k(
        "k-fork",
        "session-start",
        "SessionStart",
        json!({"source": "resume"}),
    );
    assert!(context(&fork).contains(guide), "{fork}");
    assert!(!context(&say("k-fork", json!({}))).contains(guide));

    // A session whose start did not run.
    let unstarted = say("k-unstarted", json!({}));
    assert!(context(&unstarted).contains(guide), "{unstarted}");

    let elsewhere = tempfile::tempdir().unwrap();
    let e = elsewhere.path();
    for (harness, silent) in [("kimi", true), ("codex", false)] {
        let input = kimi("UserPromptSubmit", "k-2", e, json!({"prompt": "hi"}));
        let mut cmd = nomd_cmd(e, &db);
        let mut child = cmd
            .env_remove("NOMD_DB")
            .args(["hook", "--harness", harness, "prompt"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        common::feed(&mut child, &input.to_string());
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        assert_eq!(
            out.stdout.is_empty() && out.stderr.is_empty(),
            silent,
            "{harness}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// #652: `init --harness zcode` writes ZCode's file, kept as it is by a
/// second run, and says of an `.agents/mcp.json` ZCode then ignores; its
/// server points to the guide the start brings. ZCode's hooks work with its
/// input, and a call in the session `_meta` names; a subagent, a session of
/// its own to ZCode, gets its guide and the rules its shell commands
/// trigger (#795), opens none of nomd's, and its call is
/// its parent session's, as its agent.
#[test]
fn zcodes_files_hooks_and_server() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["Retry the upload on 503", "Split the parser module"]);
    std::fs::create_dir(d.join(".agents")).unwrap();
    std::fs::write(
        d.join(".agents").join("mcp.json"),
        r#"{"mcpServers": {"mine": {"command": "x"}}}"#,
    )
    .unwrap();
    let init = || ok(d, &db, &["init", "--harness", "zcode"], &[]);
    let out = init();
    assert!(out.contains("ZCode hooks installed"), "{out}");
    assert!(out.contains("ZCode MCP server registered"), "{out}");
    assert!(out.contains("note: ZCode ignores"), "{out}");
    let config = d.join(".zcode").join("config.json");
    let written = std::fs::read_to_string(&config).unwrap();
    let out = init();
    assert!(out.contains("ZCode hooks already installed"), "{out}");
    assert!(!out.contains("note: ZCode ignores"), "{out}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), written);
    let added = ok(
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
    assert!(added.contains("nomd added it: ZCode"), "{added}");
    let out = init();
    assert!(out.contains("ZCode hooks already installed"), "{out}");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(v["hooks"]["events"]["PreToolUse"][0]["matcher"], "Bash");

    // The user turns that hook off: a new rule, and `init`, leave it so.
    let mut off = v.clone();
    off["hooks"]["events"]["PreToolUse"][0]["hooks"][0]["enabled"] = json!(false);
    std::fs::write(&config, off.to_string()).unwrap();
    let rule = ["rule", "add", "Push by hand", "--when-cmd", "git push*"];
    let said = ok(d, &db, &rule, &[]);
    assert!(
        said.contains("is turned off in") && !said.contains("nomd added it"),
        "{said}"
    );
    let out = init();
    assert!(
        out.contains("nomd's hook of PreToolUse is turned off"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&config).unwrap(), off.to_string());
    // So does `init` when it is off in the user's own file (#796).
    let users = d.join(".zcode").join("cli").join("config.json");
    std::fs::create_dir_all(users.parent().unwrap()).unwrap();
    std::fs::write(&users, off.to_string()).unwrap();
    let mut without = v.clone();
    without["hooks"]["events"]["PreToolUse"] = json!([]);
    std::fs::write(&config, without.to_string()).unwrap();
    let out = init();
    assert!(
        out.contains(&format!(
            "nomd's hook of PreToolUse is turned off in {}",
            users.display()
        )),
        "{out}"
    );
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        without.to_string()
    );
    std::fs::remove_file(&users).unwrap();
    std::fs::write(&config, v.to_string()).unwrap();

    let guide = "memory lives in the nomd database";
    let z = |session: &str, event: &str, name: &str, more: Value| {
        let mut input = json!({"hook_event_name": name, "hookEventName": name,
                               "session_id": session, "sessionId": session,
                               "cwd": d.to_str().unwrap(), "permission_mode": "default",
                               "agent_type": "main"});
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        hook(d, &db, Some("zcode"), event, &input)
    };
    for source in ["startup", "compact"] {
        let start = z(
            "sess_a",
            "session-start",
            "SessionStart",
            json!({"source": source}),
        );
        assert!(context(&start).contains(guide), "{source}: {start}");
    }
    let prompt = z(
        "sess_a",
        "prompt",
        "UserPromptSubmit",
        json!({"prompt": "what is left in #1?"}),
    );
    assert!(context(&prompt).contains("Retry the upload"), "{prompt}");

    let child = "sess_subagent_agent_7";
    let start = z(
        child,
        "session-start",
        "SessionStart",
        json!({"source": "startup"}),
    );
    assert!(context(&start).contains("You are a subagent"), "{start}");
    assert_eq!(
        z(child, "prompt", "UserPromptSubmit", json!({"prompt": "#2"})),
        Value::Null
    );
    assert_eq!(z(child, "stop", "Stop", json!({})), Value::Null);
    // The rules of its shell commands (#795): each time, since no session
    // records them given; the main conversation gets them once.
    let run = |session: &str, command: &str| {
        let call = json!({"tool_name": "Bash", "tool_use_id": "call_1",
                          "tool_input": {"command": command}});
        z(session, "pre-tool-use", "PreToolUse", call)
    };
    for session in [child, child, "sess_workflow_w1", "sess_a"] {
        let rules = run(session, "git tag v1.2");
        assert!(
            context(&rules).contains("Tag only from main"),
            "{session}: {rules}"
        );
    }
    assert_eq!(run("sess_a", "git tag v1.3"), Value::Null);
    assert_eq!(run(child, "git status"), Value::Null);
    assert_eq!(run("sess_unknown", "git tag v1.2"), Value::Null);

    let (mut server, init) = Client::start(d, &db, &["--harness", "zcode"], &[]);
    let instructions = init["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("Its usage guide opens"),
        "{instructions}"
    );
    server.call("claim", json!({"id": 1}), json!({"session_id": "sess_a"}));
    server.call(
        "claim",
        json!({"id": 2}),
        json!({"session_id": child, "root_session_id": "sess_a"}),
    );
    let holder = |id: i64| ok(d, &db, &["show", &id.to_string()], &[]);
    assert!(holder(1).contains("session-1"), "{}", holder(1));
    assert!(
        holder(2).contains(&format!("session-1/{child}")),
        "{}",
        holder(2)
    );
    server.close();
    assert_eq!(session_rows(&db).len(), 1, "the subagent opened none");

    let asked = z("sess_a", "stop", "Stop", json!({"stop_hook_active": false}));
    assert_eq!(asked["decision"], "block", "{asked}");
}

/// #648: Kimi Code's input, the message as a list of parts, brings what
/// the message points at; a message of Kimi Code's that begins as one
/// Claude Code writes itself is the user's there.
#[test]
fn kimi_codes_input_brings_the_context_of_its_message() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["Retry the upload on 503", "Split the parser module"]);
    let kimi_hook = |event: &str, name: &str, more: Value| {
        hook(d, &db, Some("kimi"), event, &kimi(name, "kimi-1", d, more))
    };
    let start = kimi_hook(
        "session-start",
        "SessionStart",
        json!({"source": "startup", "model": "kimi-k3", "profile": "default"}),
    );
    assert!(context(&start).contains("nomd"), "{start}");
    let parts = json!({"prompt": [
        {"type": "text", "text": "what is left in"},
        {"type": "image", "url": "file:///shot.png"},
        {"type": "text", "text": "#1?"},
    ]});
    let prompt = kimi_hook("prompt", "UserPromptSubmit", parts);
    assert!(
        context(&prompt).contains("Retry the upload on 503"),
        "{prompt}"
    );

    // Claude Code's own notification gets nothing in Claude Code; the
    // same text is the user's in Kimi Code.
    let note = "<task-notification> the build of #2 passed";
    let cc = json!({"session_id": "cc-1", "cwd": d.to_str().unwrap()});
    hook(d, &db, None, "session-start", &cc);
    let mut auto = cc.clone();
    auto["prompt"] = json!(note);
    assert_eq!(hook(d, &db, None, "prompt", &auto), Value::Null);
    let user = kimi_hook("prompt", "UserPromptSubmit", json!({"prompt": note}));
    assert!(context(&user).contains("Split the parser module"), "{user}");
}

/// #648: Kimi Code's PreToolUse has the call's id in `tool_call_id`: the
/// call is recorded by it there, and by `tool_use_id` everywhere else.
#[test]
fn kimi_code_records_a_call_by_its_tool_call_id() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["One"]);
    let start = kimi("SessionStart", "kimi-2", d, json!({"source": "startup"}));
    hook(d, &db, Some("kimi"), "session-start", &start);
    let cc = json!({"session_id": "cc-2", "cwd": d.to_str().unwrap()});
    hook(d, &db, None, "session-start", &cc);
    let call = |id: Value| {
        let mut v = kimi(
            "PreToolUse",
            "kimi-2",
            d,
            json!({"tool_name": "mcp__nomd__show"}),
        );
        v.as_object_mut()
            .unwrap()
            .extend(id.as_object().unwrap().clone());
        v
    };
    for (harness, input) in [
        (Some("kimi"), call(json!({"tool_call_id": "call_k"}))),
        (Some("kimi"), call(json!({"tool_use_id": "tu_k"}))),
        (None, {
            let mut v = cc.clone();
            v["tool_name"] = json!("mcp__nomd__show");
            v["tool_call_id"] = json!("call_c");
            v["tool_use_id"] = json!("tu_c");
            v
        }),
    ] {
        assert_eq!(hook(d, &db, harness, "pre-tool-use", &input), Value::Null);
    }
    let store = open(&db);
    let session = |ext: &str| -> i64 {
        store
            .connection()
            .query_row(
                "SELECT id FROM sessions WHERE external_id = ?1",
                [ext],
                |r| r.get(0),
            )
            .unwrap()
    };
    let origin = |call: &str| store.call_origin(call).unwrap().map(|o| o.session);
    assert_eq!(origin("call_k"), Some(session("kimi-2")));
    assert_eq!(origin("tu_k"), None);
    assert_eq!(origin("tu_c"), Some(session("cc-2")));
    assert_eq!(origin("call_c"), None);
}

/// #651: an OpenCode subagent is a session of its own there, whose id is
/// all its MCP calls (`_meta`) and its shell (`OPENCODE_SESSION_ID`) have.
/// Once SubagentStart has run, both work in its parent's session, as its
/// subagent; when it stops, what it held is released, and no session of
/// nomd's was opened for it.
#[test]
fn an_opencode_subagent_works_in_its_parents_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let start = json!({"session_id": "ses_p", "cwd": d.to_str().unwrap(), "source": "startup"});
    hook(d, &db, Some("opencode"), "session-start", &start);
    let sub = json!({"session_id": "ses_p", "cwd": d.to_str().unwrap(),
                     "agent_id": "ses_kid", "agent_type": "explore"});
    let out = hook(d, &db, Some("opencode"), "subagent-start", &sub);
    assert!(context(&out).contains("You are a subagent"), "{out}");

    let (mut server, _) = Client::start(d, &db, &["--harness", "opencode"], &[]);
    claim_in(&mut server, 1, "ses_kid", "session-1/ses_kid");
    claim_in(&mut server, 2, "ses_p", "session-1\n");
    let out = ok(
        d,
        &db,
        &["start", "3"],
        &[("OPENCODE_SESSION_ID", "ses_kid")],
    );
    assert!(
        out.starts_with("#3 -> in_progress, claimed by session-1/ses_kid\n"),
        "{out}"
    );
    hook(d, &db, Some("opencode"), "subagent-stop", &sub);
    assert_eq!(
        holders(&db),
        [(1, None), (2, Some("session-1".to_owned())), (3, None)]
    );
    server.close();
    assert_eq!(session_rows(&db).len(), 1);
}

/// #651: the rules read OpenCode's command the way the shell its plugin
/// names writes it: a here-document is Bash's, and in PowerShell the line in it is
/// a command.
#[test]
fn opencodes_command_is_read_as_the_shell_its_plugin_names() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    let rule = [
        "rule",
        "add",
        "Tag only from main",
        "--when-cmd",
        "git tag*",
    ];
    ok(d, &db, &rule, &[]);
    for (shell, brings) in [("bash", false), ("pwsh", true), ("powershell", true)] {
        let input = json!({"session_id": shell, "cwd": d.to_str().unwrap()});
        hook(d, &db, Some("opencode"), "session-start", &input);
        let mut call = input.clone();
        call["tool_name"] = json!("shell");
        call["tool_input"] = json!({"command": "cat <<EOF\ngit tag v1.2\nEOF", "shell": shell});
        let out = hook(d, &db, Some("opencode"), "pre-tool-use", &call);
        assert_eq!(
            context(&out).contains("Tag only from main"),
            brings,
            "{shell}: {out}"
        );
    }
}

/// #651: `init --harness opencode` is refused, with no database made, when
/// a file of the user's is where the plugin goes; with the plugin, the MCP
/// server points to the start's guide.
#[test]
fn init_installs_opencodes_plugin_but_not_over_the_users() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let plugin = d.join(".opencode/plugins/nomd/index.ts");
    let init = ["init", "--harness", "opencode"];
    std::fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    let users = "export default {}\n";
    std::fs::write(&plugin, users).unwrap();
    let out = run(d, &db, &init, "", &[]);
    assert!(!out.status.success() && !db.exists());
    assert_eq!(std::fs::read_to_string(&plugin).unwrap(), users);
    std::fs::remove_file(&plugin).unwrap();

    ok(d, &db, &init, &[]);
    assert!(plugin.is_file());
    let (server, info) = Client::start(d, &db, &["--harness", "opencode"], &[]);
    let guide = info["instructions"].as_str().unwrap();
    assert!(guide.contains("opens every session"), "{guide}");
    server.close();
}

/// #656: DeepSeek Harness has nomd's MCP server alone: `init` says the row
/// for its YAML and writes nothing of it, and a handoff from its agent's
/// shell never goes into the session of another harness.
#[test]
fn deepseek_harness_has_the_server_alone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let out = ok(d, &db, &["init", "--harness", "dsh"], &[]);
    assert!(out.contains("args: ['mcp', '--harness', 'dsh']"), "{out}");
    assert!(!d.join(".dsh").exists());

    let input = json!({"session_id": "cc", "cwd": d.to_str().unwrap(), "source": "startup"});
    hook(d, &db, None, "session-start", &input);
    let handoff = ["handoff", "--summary", "done", "--next", "more"];
    let out = ok(d, &db, &handoff, &[("DSH_SESSION_ID", "dsh-1")]);
    assert!(out.starts_with("session 2 recorded"), "{out}");
}

/// #793: the server as the MCP client of DeepSeek Harness 0.4.0-alpha.1
/// starts it, by its source: in the folder dsh runs in, one process asked
/// only `server/discover` and closed, then another that gets its first
/// request with no `initialize`. The first brings the guide, within what dsh
/// takes, and opens no session; the second finds the project's database, and
/// its calls, which name no conversation, share one session.
#[test]
fn deepseek_harness_probes_the_server_then_calls_it_without_initialize() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    // What git takes for a repository, with no git run here.
    for folder in ["objects", "refs"] {
        std::fs::create_dir_all(d.join(".git").join(folder)).unwrap();
    }
    std::fs::write(d.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let db = d.join(".git").join("nomd").join("state.db");
    ok(d, &db, &["init", "--harness", "dsh"], &[]);

    let spawn = || {
        let mut cmd = nomd_cmd(d, &db);
        cmd.env_remove("NOMD_DB").args(["mcp", "--harness", "dsh"]);
        Client::of(&mut cmd)
    };
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "dsh-mcp-client", "version": "0.0.1"},
        "io.modelcontextprotocol/clientCapabilities": {}
    });

    let mut probe = spawn();
    let found = probe.request("server/discover", json!({"_meta": meta}));
    let guide = found["result"]["instructions"].as_str().unwrap();
    assert!(guide.contains("record_session"), "{guide}");
    // dsh refuses the whole connection over 32,768 bytes, its heading in.
    let given = format!("### MCP server: nomd\n\n{}", guide.trim_end());
    assert!(given.len() <= 32_768, "{} bytes", given.len());
    probe.close();
    assert_eq!(session_rows(&db).len(), 0);

    let mut server = spawn();
    let listed = server.request("tools/list", json!({"_meta": meta}));
    assert!(listed["result"]["tools"].is_array(), "{listed}");
    for title in ["from one conversation", "from another"] {
        server.call("create_item", json!({"title": title}), meta.clone());
    }
    assert_eq!(session_rows(&db).len(), 1);
    server.close();
}

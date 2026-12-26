//! What the hooks give the agent, and what is kept of it: the context of a
//! message and the messages that get none, the rule of a command before it
//! runs, the secrets masked.

use super::*;

/// A message Claude Code writes itself (a subagent's report, a task's
/// notification) reaches UserPromptSubmit like the user's, but picks no
/// context and is not the session's last request (#147).
#[test]
fn an_automatic_message_gets_no_context() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(
        d,
        &db,
        &["add", "Parser drops BOM", "--body", "seen on Windows"],
    );
    let cwd = d.to_str().unwrap();
    let prompt = |text: &str| {
        hook(
            d,
            &db,
            "prompt",
            json!({"session_id": "claude-1", "cwd": cwd, "prompt": text}),
        )
    };
    let p = prompt("look at #1");
    assert!(context(&p).contains("Parser drops BOM"), "{p}");
    ok(
        d,
        &db,
        &["add", "Lexer is slow", "--body", "seen on big files"],
    );
    for text in [
        "<agent-message from=\"a1\">\n[Subagent hand-back] created #2, see #1</agent-message>",
        "  <task-notification>\n<task-id>a1</task-id> #2 done</task-notification>",
        "[SYSTEM NOTIFICATION - NOT USER INPUT] #2",
    ] {
        assert_eq!(prompt(text), Value::Null, "{text}");
    }
    let s = open(&db);
    let last: String = s
        .connection()
        .query_row("SELECT last_prompt FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(last, "look at #1");
    // The user's own message still gets it.
    assert!(context(&prompt("and #2?")).contains("seen on big files"));
}

#[test]
fn everything_a_hook_sends_is_recorded() {
    // #103: what reaches the agent and what the session page shows are
    // the same text, piece by piece.
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["rule", "add", "Answer in Portuguese", "--always"]);
    ok(d, &db, &["brief", "--set", "A parser for config files."]);
    ok(
        d,
        &db,
        &["add", "Parser drops BOM", "--body", "seen on Windows files"],
    );
    ok(d, &db, &["add", "Write the docs", "--priority", "1"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "old", "cwd": cwd}),
    );
    ok_as(
        d,
        &db,
        &["handoff", "--summary", "did a", "--next", "do b"],
        "old",
    );

    let input = json!({"session_id": "new", "cwd": cwd});
    let (_, mut last) = recorded_since(&db, 0);
    let start = hook(d, &db, "session-start", input.clone());
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert!(context(&start).contains("do b"), "{start}");
    assert_eq!(text, context(&start), "SessionStart");

    let mut prompt = input.clone();
    prompt["prompt"] = json!("look at #1, the parser drops the BOM");
    let p = hook(d, &db, "prompt", prompt);
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert!(context(&p).contains("seen on Windows files"), "{p}");
    assert_eq!(text, context(&p), "UserPromptSubmit");

    ok_as(d, &db, &["add", "Found on the way"], "new");
    let (_, id) = recorded_since(&db, last);
    last = id;
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(stop["decision"], "block", "{stop}");
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert_eq!(text, stop["reason"].as_str().unwrap(), "Stop");

    // The rule a command triggers (#202).
    ok(
        d,
        &db,
        &["rule", "add", "Tag by hand", "--when-cmd", "git tag*"],
    );
    let (_, id) = recorded_since(&db, last);
    last = id;
    let mut command = input.clone();
    command["tool_name"] = json!("Bash");
    command["tool_input"] = json!({"command": "git tag v1"});
    let pre = hook(d, &db, "pre-tool-use", command);
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert!(context(&pre).contains("Tag by hand"), "{pre}");
    assert_eq!(text, context(&pre), "PreToolUse");

    // A subagent's guide (#150).
    let mut sub = input.clone();
    sub["agent_id"] = json!("agent-1");
    sub["agent_type"] = json!("general-purpose");
    let guide = hook(d, &db, "subagent-start", sub);
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert!(context(&guide).contains("You are a subagent"), "{guide}");
    assert_eq!(text, context(&guide), "SubagentStart");

    // PreCompact (#129): plain stdout, the summary's instructions, with
    // the items the conversation has: given (#1) or written by it (#3).
    let out = nomd(d, &db, &["hook", "pre-compact"], &input.to_string());
    assert!(out.status.success());
    let compact = String::from_utf8(out.stdout).unwrap();
    assert!(compact.contains("Current state:"), "{compact}");
    assert!(compact.contains("Parser drops BOM"), "{compact}");
    assert!(compact.contains("Found on the way"), "{compact}");
    assert!(
        !compact.contains("seen on Windows files"),
        "no bodies: {compact}"
    );
    let (text, _) = recorded_since(&db, last);
    assert_eq!(text, compact, "PreCompact");
    // After the compaction the conversation has none of them: nothing.
    let mut after = input.clone();
    after["source"] = json!("compact");
    hook(d, &db, "session-start", after);
    let out = nomd(d, &db, &["hook", "pre-compact"], &input.to_string());
    assert!(out.status.success());
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// #169: a key in the user's message is masked before it is stored (and
/// before the relevance judge would see it); a key in `nomd add` is
/// refused.
#[test]
fn a_secret_in_the_message_is_masked_and_in_an_item_refused() {
    let (dir, db) = new_project();
    let d = dir.path();
    let token = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
    hook(
        d,
        &db,
        "prompt",
        json!({"session_id": "cc-1", "cwd": d, "prompt": format!("deploy with {token}")}),
    );
    let s = open(&db);
    let stored: i64 = s
        .connection()
        .query_row(
            "SELECT (SELECT count(*) FROM sessions WHERE last_prompt LIKE '%ghp_%')
                  + (SELECT count(*) FROM injections WHERE message LIKE '%ghp_%')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored, 0);
    let last: String = s
        .connection()
        .query_row("SELECT last_prompt FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert!(last.contains("[secret: a GitHub token]"), "{last}");
    drop(s);

    let out = nomd(
        d,
        &db,
        &["add", "Deploy", "--body", &format!("key {token}")],
        "",
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("secret") && !err.contains("ghp_"), "{err}");
}

/// #483: an Anthropic key in its documented shape whose hyphens leave only
/// runs shorter than 16, and a Helicone key of its older shape whose groups
/// are all words (both built at run time), in a URL, are masked in the
/// user's message and refused in `nomd add`; the slug of scikit-learn in
/// the same message is kept.
#[test]
fn an_sk_key_with_short_runs_is_masked_and_a_slug_kept() {
    let (dir, db) = new_project();
    let d = dir.path();
    let body = "Fake_0nly-".repeat(10);
    let key = format!("sk-ant-api03-{}AA", &body[..93]);
    let tail = &key[key.len() - 20..];
    let url = format!("https://console.example.com/keys/{key}/edit");
    let slug = "https://example.com/blog/sk-learn-tutorial-2024-intro";
    let groups = ["fake", "only", "body", "keys"]
        .map(|w| format!("{w}042"))
        .join("-");
    let helicone = format!("sk-{groups}");
    let gateway = format!("https://gateway.example.com/{helicone}/v1");
    hook(
        d,
        &db,
        "prompt",
        json!({"session_id": "cc-1", "cwd": d, "prompt": format!("{url} and {slug} via {gateway}")}),
    );
    let s = open(&db);
    let last: String = s
        .connection()
        .query_row("SELECT last_prompt FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        last,
        format!(
            "https://console.example.com/keys/[secret: an Anthropic API key]/edit and {slug} \
             via https://gateway.example.com/[secret: an API key (sk-)]/v1"
        )
    );
    for secret in [tail, groups.as_str()] {
        let stored: i64 = s
            .connection()
            .query_row(
                "SELECT count(*) FROM injections WHERE instr(message, ?1) > 0",
                [secret],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, 0, "{secret}");
    }
    drop(s);

    let out = nomd(d, &db, &["add", "Key", "--body", &url], "");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("an Anthropic API key") && !err.contains(tail),
        "{err}"
    );
    let out = nomd(d, &db, &["add", "Gateway", "--body", &gateway], "");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("an API key (sk-)") && !err.contains(&groups),
        "{err}"
    );
    let out = nomd(d, &db, &["add", "Article", "--body", slug], "");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #202: a rule with a command trigger comes before the agent runs the
/// command (PreToolUse on shell commands), once per conversation. #688:
/// `init --hooks` installs the hook on shell commands with no such rule,
/// for the nomd a subagent runs there (#525), and adds it to an install
/// from before; there, a rule made first adds it itself (#708).
/// #264: for every tool that runs one (Bash, PowerShell, Monitor), and an
/// install with only `Bash` gets the others. #458: each tool's command
/// read as its shell writes it.
#[test]
fn a_command_brings_its_rule_before_it_runs() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");
    ok(d, &db, &["init", "--hooks"]);
    let read =
        || -> Value { serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap() };
    let shell_groups = || -> Vec<Value> {
        let groups = read()["hooks"]["PreToolUse"].as_array().unwrap().clone();
        for g in &groups {
            assert_eq!(g["hooks"][0]["command"], json!("nomd"));
            assert_eq!(g["hooks"][0]["args"], json!(["hook", "pre-tool-use"]));
        }
        groups
            .into_iter()
            .skip(1)
            .map(|g| g["matcher"].clone())
            .collect()
    };
    let all = vec![json!("Bash"), json!("PowerShell"), json!("Monitor")];
    assert_eq!(shell_groups(), all, "with no rule");
    // An install from before #688, with no hook on shell commands: `init
    // --hooks` adds it, and so does a rule made first (below).
    let mut before = read();
    before["hooks"]["PreToolUse"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    std::fs::write(&settings, before.to_string()).unwrap();
    let out = ok(d, &db, &["init", "--hooks"]);
    assert!(out.contains("hooks installed"), "{out}");
    assert_eq!(shell_groups(), all);
    std::fs::write(&settings, before.to_string()).unwrap();

    // #332: a pattern with a separator would be listed and never match.
    let out = nomd(
        d,
        &db,
        &[
            "rule",
            "add",
            "Never pipe into sh",
            "--when-cmd",
            "curl * | sh",
        ],
        "",
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("trigger `curl * | sh` never matches"), "{err}");
    assert!(err.contains("one pattern per command"), "{err}");
    assert_eq!(ok(d, &db, &["rule", "ls", "--all"]), "(no rules)\n");

    let out = ok(
        d,
        &db,
        &[
            "rule",
            "add",
            "Write the release notes by hand, never only the commits",
            "--when",
            "release",
            "--when-cmd",
            "git tag*",
        ],
    );
    assert!(
        out.contains("nomd added it: Claude Code (PreToolUse on Bash, PowerShell, Monitor)"),
        "{out}"
    );
    assert!(ok(d, &db, &["rule", "ls"]).contains("comes with: \"release\", `git tag*`"));
    // The rule added the hook itself (#708).
    assert_eq!(shell_groups(), all);
    ok(d, &db, &["init", "--hooks"]);
    assert_eq!(shell_groups(), all);
    ok(d, &db, &["init", "--hooks"]);
    assert_eq!(shell_groups(), all);
    // Installed: a new command trigger needs nothing more.
    let when = |more: &[&str]| {
        let args = [
            "rule", "when", "1", "--word", "release", "--cmd", "git tag*",
        ];
        ok(d, &db, &[&args[..], more].concat())
    };
    let out = when(&["--cmd", "gh release*"]);
    assert!(!out.contains("nomd init --hooks"), "{out}");

    // An install from before #264: only Bash. A new command trigger adds
    // the other tools.
    let mut old = read();
    old["hooks"]["PreToolUse"]
        .as_array_mut()
        .unwrap()
        .truncate(2);
    std::fs::write(&settings, old.to_string()).unwrap();
    assert_eq!(shell_groups(), vec![json!("Bash")]);
    // Not for a rule that is off, until it is on again.
    ok(d, &db, &["rule", "off", "1"]);
    let out = when(&[]);
    assert!(!out.contains("note:"), "{out}");
    assert_eq!(shell_groups(), vec![json!("Bash")]);
    let out = ok(d, &db, &["rule", "on", "1"]);
    assert!(out.contains("nomd added it"), "{out}");
    assert_eq!(shell_groups(), all);
    // One group of the user's for the three tools is the hook too.
    let split = read();
    let mut joined = split.clone();
    let groups = joined["hooks"]["PreToolUse"].as_array_mut().unwrap();
    groups.truncate(2);
    groups[1]["matcher"] = json!("Bash|PowerShell|Monitor");
    std::fs::write(&settings, joined.to_string()).unwrap();
    let out = when(&["--cmd", "gh release*"]);
    assert!(!out.contains("note:"), "{out}");
    ok(d, &db, &["init", "--hooks"]);
    assert_eq!(shell_groups(), vec![json!("Bash|PowerShell|Monitor")]);
    std::fs::write(&settings, split.to_string()).unwrap();
    ok(d, &db, &["init", "--hooks"]);
    assert_eq!(shell_groups(), all);

    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let run = |session: &str, tool: &str, command: &str| {
        hook(
            d,
            &db,
            "pre-tool-use",
            json!({"session_id": session, "cwd": cwd, "tool_name": tool,
                   "tool_input": {"command": command}, "tool_use_id": "toolu_1"}),
        )
    };
    assert_eq!(run("claude-1", "Bash", "git status"), Value::Null);
    // PowerShell, the main shell on Windows (#264).
    let v = run("claude-1", "PowerShell", "git tag v1");
    assert_eq!(
        v["hookSpecificOutput"]["hookEventName"],
        json!("PreToolUse")
    );
    assert!(
        context(&v).contains("R1 (project): Write the release notes"),
        "{v}"
    );
    assert_eq!(
        run("claude-1", "Bash", "git tag v2"),
        Value::Null,
        "the conversation has it"
    );
    // Another tool with a `command` is not a shell.
    assert_eq!(run("claude-1", "Task", "git tag v2"), Value::Null);
    // Recorded as what reached the agent, via the hook, with the command
    // where a message would be and the signal that brought it.
    let c = rusqlite::Connection::open(&db).unwrap();
    let (message, signals): (String, String) = c
        .query_row(
            "SELECT message, signals FROM injections
              WHERE target_type = 'rule' AND via = 'PreToolUse'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (message.as_str(), signals.as_str()),
        ("$ git tag v1", "trigger")
    );
    // A session the hooks did not open gets nothing.
    let other = hook(
        d,
        &db,
        "pre-tool-use",
        json!({"session_id": "unknown", "cwd": cwd, "tool_name": "Bash",
               "tool_input": {"command": "git tag v3"}}),
    );
    assert_eq!(other, Value::Null);
    // Monitor runs a command too; one on a WebSocket has none.
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-2", "cwd": cwd, "source": "startup"}),
    );
    let ws = hook(
        d,
        &db,
        "pre-tool-use",
        json!({"session_id": "claude-2", "cwd": cwd, "tool_name": "Monitor",
               "tool_input": {"ws": {"url": "wss://example.test"}}}),
    );
    assert_eq!(ws, Value::Null);
    let v = run("claude-2", "Monitor", "cd x && git tag v4");
    assert!(
        context(&v).contains("R1 (project): Write the release notes"),
        "{v}"
    );

    // #458: each tool's command is read as its shell writes it. In
    // PowerShell `` `" `` is an escaped quote, and its 5.1 chain is
    // `A; if ($?) { B }`; in Bash the backtick escapes nothing, and a
    // here-document is text.
    let start = |session: &str| {
        hook(
            d,
            &db,
            "session-start",
            json!({"session_id": session, "cwd": cwd, "source": "startup"}),
        );
    };
    let quoted = "git commit -m \"not yet`\"; git tag v5\"";
    start("claude-3");
    assert_eq!(run("claude-3", "PowerShell", quoted), Value::Null);
    let v = run(
        "claude-3",
        "PowerShell",
        "cargo test; if ($?) { git tag v1.2.0 }",
    );
    assert!(
        context(&v).contains("R1 (project): Write the release notes"),
        "{v}"
    );
    start("claude-4");
    let heredoc = "python - <<'EOF'\nprint(\"cd x && git tag v4\")\nEOF";
    assert_eq!(run("claude-4", "Bash", heredoc), Value::Null);
    let v = run("claude-4", "Bash", quoted);
    assert!(
        context(&v).contains("R1 (project): Write the release notes"),
        "{v}"
    );
}

/// #305: the messages with context are the user's messages, told apart by
/// the message hook's call in the session's log: the rules two commands
/// bring before they run are no message, and two messages recorded in one
/// second are two.
#[test]
fn the_messages_with_context_are_the_users() {
    let (dir, db) = new_project();
    let d = dir.path();
    for title in ["Write the parser", "Write the lexer", "Write the printer"] {
        ok(d, &db, &["add", title]);
    }
    for (text, command) in [
        ("Write the release notes by hand", "git tag*"),
        ("Publish a release only after CI", "gh release*"),
    ] {
        ok(d, &db, &["rule", "add", text, "--when-cmd", command]);
    }
    let cwd = d.to_str().unwrap();
    let with = |more: Value| {
        let mut v = json!({"session_id": "cc-305", "cwd": cwd});
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    };
    hook(d, &db, "session-start", with(json!({"source": "startup"})));
    let prompt = |text: &str| hook(d, &db, "prompt", with(json!({ "prompt": text })));
    assert!(context(&prompt("look at #1")).contains("Write the parser"));
    for (n, command) in ["git tag v1", "gh release create v1"].iter().enumerate() {
        let v = hook(
            d,
            &db,
            "pre-tool-use",
            with(
                json!({"tool_name": "Bash", "tool_use_id": format!("tu-{n}"),
                        "tool_input": {"command": command}}),
            ),
        );
        assert!(
            context(&v).contains(&format!("R{} (project)", n + 1)),
            "{v}"
        );
    }
    let store = open(&db);
    let sid: i64 = store
        .connection()
        .query_row(
            "SELECT id FROM sessions WHERE external_id = 'cc-305'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let st = store.session_stat(sid).unwrap().unwrap();
    assert_eq!((st.prompts_with_context, st.rules), (1, 2), "{st:?}");

    // Two more messages, and every entry in one second.
    assert!(context(&prompt("and #2")).contains("Write the lexer"));
    assert!(context(&prompt("and #3")).contains("Write the printer"));
    store
        .connection()
        .execute(
            "UPDATE injections SET at = '2026-12-13T10:00:00Z' WHERE session_id = ?1",
            [sid],
        )
        .unwrap();
    let st = store.session_stat(sid).unwrap().unwrap();
    assert_eq!(st.prompts_with_context, 3, "{st:?}");
}

/// #382: `nomd context --claim` prints the decisions and notes related to
/// the item, or says there is none; `--judge off` overrides the judge of
/// the environment, there and with `--prompt`; and `compare` with no judge
/// to run says so of both, after the mechanical selection's numbers.
#[test]
fn context_for_a_claim_and_with_the_judge_off() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Parser de configuração"]);
    let note = "Parser de configuração em TOML";
    ok(d, &db, &["add", note, "--kind", "note"]);
    ok(d, &db, &["add", "Zebra"]);
    // The judge of the environment would leave everything out.
    let fake = fake_relevance_claude(d);
    let args = d.join("args.txt");
    let env = [
        ("NOMD_RELEVANCE", "claude"),
        ("NOMD_JUDGE_CMD", fake.to_str().unwrap()),
    ];
    let run = |cmd: &[&str]| -> (String, bool) {
        let _ = std::fs::remove_file(&args);
        let out = nomd_env(d, &db, cmd, "", None, &env);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{cmd:?}: {err}");
        (String::from_utf8(out.stdout).unwrap(), args.exists())
    };
    let none = "(no related decision or note)\n";

    let (out, judged) = run(&["context", "--claim", "1"]);
    assert!(judged && out == none, "{judged} {out}");
    let (out, judged) = run(&["context", "--claim", "1", "--judge", "off"]);
    assert!(!judged && out.contains(note), "{judged} {out}");
    let (out, _) = run(&["context", "--claim", "3", "--judge", "off"]);
    assert_eq!(out, none);
    let shown = ok(d, &db, &["show", "1"]);
    assert!(!shown.contains("claimed by:"), "not claimed: {shown}");

    let prompt = ["context", "--prompt", "parser de configuração", "--judge"];
    let (out, judged) = run(&[&prompt[..], &["off"]].concat());
    assert!(!judged && out.contains(note), "{judged} {out}");
    assert!(out.lines().last().unwrap().starts_with("-- ~"), "{out}");

    let mut cmd = nomd_cmd();
    for var in [
        "CLAUDE_CODE_SESSION_ID",
        "TYPESAFE_API_KEY",
        "NOMD_JUDGE_CMD",
    ] {
        cmd.env_remove(var);
    }
    let out = cmd
        .env("NOMD_DB", &db)
        .env("PATH", d)
        .args([&prompt[..], &["compare"]].concat())
        .current_dir(d)
        .output()
        .unwrap();
    assert!(out.status.success());
    let out = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(lines[0].starts_with("off "), "{out}");
    assert!(lines[0].contains(" tokens injected, "), "{out}");
    assert!(lines[1].starts_with("jev    unavailable: "), "{out}");
    assert!(lines[2].starts_with("haiku  unavailable: "), "{out}");
}

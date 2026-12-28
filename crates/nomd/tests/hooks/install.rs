//! `nomd init --hooks`: what it writes in Claude Code's settings, what it
//! leaves as it is there, and what an earlier nomd wrote that it changes.

use super::*;

#[test]
fn install_merges_into_existing_settings() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(
        &settings,
        r#"{"permissions":{"allow":["Bash(ls)"]},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo bye"}]}]}}"#,
    )
    .unwrap();

    assert!(ok(d, &db, &["init", "--hooks"]).contains("hooks installed"));
    assert!(ok(d, &db, &["init", "--hooks"]).contains("hooks already installed"));

    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v["permissions"]["allow"][0], "Bash(ls)");
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["permissions", "hooks", "autoMemoryEnabled"],
        "key order kept"
    );
    assert_eq!(v["autoMemoryEnabled"], false);
    let stop = v["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop.len(), 2, "existing hook kept: {stop:?}");
    assert_eq!(stop[0]["hooks"][0]["command"], "echo bye");
    for (event, arg) in EVENTS {
        let groups = v["hooks"][event].as_array().unwrap();
        // Exec form (#519): Claude Code starts nomd with no shell.
        assert_eq!(
            groups.last().unwrap()["hooks"][0],
            json!({"type": "command", "command": "nomd", "args": ["hook", arg], "timeout": 30}),
            "{event}"
        );
    }
    // Only nomd's own tools: the hook records which subagent called (#146).
    assert_eq!(
        v["hooks"]["PreToolUse"][0]["matcher"],
        json!("mcp__nomd__.*")
    );
    assert!(v["hooks"]["Stop"][1].get("matcher").is_none());
}

/// #885: nomd's SubagentStart under some agent types is completed with a
/// group for the others; its SubagentStop under a regular expression is left
/// as it is, and `init --hooks` says so each time.
#[test]
fn install_completes_a_partial_subagent_hook() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let under = |matcher: &str, arg: &str| {
        json!([{"matcher": matcher, "hooks": [
            {"type": "command", "command": "nomd", "args": ["hook", arg]}
        ]}])
    };
    let stop = under("Exp.*", "subagent-stop");
    let before = json!({"hooks": {
        "SubagentStart": under("Explore", "subagent-start"),
        "SubagentStop": stop.clone(),
    }});
    std::fs::write(&settings, before.to_string()).unwrap();

    for said in ["hooks installed (", "no hooks added ("] {
        let out = ok(d, &db, &["init", "--hooks"]);
        let said = format!("{said}SubagentStop may not run every time");
        assert!(out.contains(&said), "{out}");
        assert!(!out.contains("already installed"), "{out}");
        assert!(out.contains("note: nomd's SubagentStop hook"), "{out}");
        assert!(!out.contains("nomd's SubagentStart hook"), "{out}");
    }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    let start = v["hooks"]["SubagentStart"].as_array().unwrap();
    assert_eq!(start.len(), 2, "{start:?}");
    assert_eq!(start[0]["matcher"], "Explore");
    assert_eq!(start[1]["matcher"], "^(?!(?:Explore)$)");
    assert_eq!(v["hooks"]["SubagentStop"], stop);
}

/// #833: nomd's SessionStart under a matcher only JavaScript reads (a
/// lookahead) runs for sources nomd cannot tell: `init --hooks` adds no group
/// that could run beside it, and says so each time, never that the hooks are
/// already installed: also when it only turns the auto memory off.
#[test]
fn install_leaves_a_session_start_it_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let start = json!([{"matcher": "^(?=startup$)startup$", "hooks": [
        {"type": "command", "command": "nomd", "args": ["hook", "session-start"]}
    ]}]);
    let before = json!({"hooks": {"SessionStart": start.clone()}});
    std::fs::write(&settings, before.to_string()).unwrap();

    for (args, said) in [
        (
            &["init", "--hooks", "--keep-auto-memory"][..],
            "hooks installed (",
        ),
        (&["init", "--hooks"], "no hooks added ("),
        (&["init", "--hooks"], "no hooks added ("),
    ] {
        let out = ok(d, &db, args);
        let said = format!("{said}SessionStart may not run every time");
        assert!(out.contains(&said), "{out}");
        assert!(!out.contains("already installed"), "{out}");
        assert!(out.contains("note: nomd's SessionStart hook"), "{out}");
        assert!(out.contains("matches every source"), "{out}");
    }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v["hooks"]["SessionStart"], start);
}

/// #885: nomd's PreCompact under a matcher that only Rust reads as `auto`
/// does not count as running for it: `init --hooks` says so.
#[test]
fn install_tells_of_a_matcher_javascript_reads_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let hooks = json!([{"type": "command", "command": "nomd", "args": ["hook", "pre-compact"]}]);
    let compact = json!([
        {"matcher": "manual", "hooks": hooks.clone()},
        {"matcher": r"^\x{61}uto$", "hooks": hooks},
    ]);
    let before = json!({"hooks": {"PreCompact": compact.clone()}});
    std::fs::write(&settings, before.to_string()).unwrap();

    let out = ok(d, &db, &["init", "--hooks"]);
    assert!(out.contains("note: nomd's PreCompact hook"), "{out}");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v["hooks"]["PreCompact"], compact);
}

/// #375: a settings file with a byte order mark (what `Set-Content
/// -Encoding UTF8` writes in PowerShell 5.1), empty or only whitespace
/// takes the hooks, read as Claude Code reads it, and keeps its mark. One
/// the hooks cannot go into stops `init --hooks` before anything is made:
/// no database, the file as it was, and the message says so.
#[test]
fn init_hooks_reads_the_settings_as_claude_code_does() {
    let permissions = r#"{"permissions":{"allow":["Bash(ls)"]}}"#;
    for (raw, bom) in [
        (format!("\u{feff}{permissions}"), true),
        (format!("\u{feff}\r\n{permissions}\r\n"), true),
        (String::new(), false),
        ("\u{feff}".to_owned(), true),
        (" \r\n\t".to_owned(), false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let db = d.join("state.db");
        let settings = d.join(".claude").join("settings.local.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, &raw).unwrap();
        let out = ok(d, &db, &["init", "--hooks"]);
        assert!(out.contains("hooks installed"), "{raw:?}: {out}");
        let text = std::fs::read_to_string(&settings).unwrap();
        assert_eq!(text.starts_with('\u{feff}'), bom, "{raw:?}: {text}");
        let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
        assert!(v["hooks"]["SessionStart"].is_array(), "{raw:?}: {v}");
        if raw.contains("permissions") {
            assert_eq!(v["permissions"]["allow"][0], "Bash(ls)", "{raw:?}");
        }
        let again = ok(d, &db, &["init", "--hooks"]);
        assert!(
            again.contains("hooks already installed"),
            "{raw:?}: {again}"
        );
    }

    for (raw, why) in [
        (r#"{"permissions":"#, "is not valid JSON"),
        ("\u{feff}[]", "the settings file is not a JSON object"),
        (
            r#"{"hooks":[]}"#,
            "\"hooks\" in the settings file is not a JSON object",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let db = d.join("state.db");
        let settings = d.join(".claude").join("settings.local.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, raw).unwrap();
        let out = nomd(d, &db, &["init", "--hooks"], "");
        assert!(!out.status.success(), "{raw:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("the hooks were not installed, and nothing was changed"),
            "{raw:?}: {err}"
        );
        assert!(err.contains(why), "{raw:?}: {err}");
        assert!(out.stdout.is_empty(), "{raw:?}");
        assert!(!db.exists(), "no database made: {raw:?}");
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), raw);
    }
}

/// The events `init --hooks` installs: Claude Code's name, nomd's word.
const EVENTS: [(&str, &str); 8] = [
    ("SessionStart", "session-start"),
    ("UserPromptSubmit", "prompt"),
    ("Stop", "stop"),
    ("PreCompact", "pre-compact"),
    ("PreToolUse", "pre-tool-use"),
    ("SubagentStart", "subagent-start"),
    ("SubagentStop", "subagent-stop"),
    ("SessionEnd", "session-end"),
];

/// #519: an install in shell form (`"command": "nomd hook <event>"`, what
/// `init --hooks` wrote before) moves to exec form in place, not beside it:
/// the two forms are two commands, and Claude Code would run both. Its
/// other fields and the user's own hooks stay where they were; the groups of
/// the shell tools move too.
#[test]
fn an_install_in_shell_form_moves_to_exec_form() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let shell = |arg: &str| json!({"type": "command", "command": format!("nomd hook {arg}"), "timeout": 30});
    let exec = |arg: &str| json!({"type": "command", "command": "nomd", "args": ["hook", arg], "timeout": 30});
    let mut hooks = serde_json::Map::new();
    for (event, arg) in EVENTS {
        hooks.insert(event.to_owned(), json!([{"hooks": [shell(arg)]}]));
    }
    hooks["PreToolUse"] = json!([
        {"matcher": "mcp__nomd__.*", "hooks": [shell("pre-tool-use")]},
        {"matcher": "Bash", "hooks": [shell("pre-tool-use")]},
        {"matcher": "PowerShell", "hooks": [shell("pre-tool-use")]},
        {"matcher": "Monitor", "hooks": [shell("pre-tool-use")]},
    ]);
    let echo = json!({"type": "command", "command": "echo bye"});
    hooks["Stop"] = json!([{"hooks": [echo, shell("stop")]}]);
    std::fs::write(
        &settings,
        json!({"hooks": hooks, "autoMemoryEnabled": false}).to_string(),
    )
    .unwrap();

    let out = ok(d, &db, &["init", "--hooks"]);
    assert!(out.contains("11 nomd hook(s) moved to exec form"), "{out}");
    assert!(!out.contains("hooks installed"), "nothing added: {out}");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    for (event, arg) in EVENTS {
        let want = match event {
            "Stop" => json!([{"hooks": [echo, exec(arg)]}]),
            "PreToolUse" => json!([
                {"matcher": "mcp__nomd__.*", "hooks": [exec(arg)]},
                {"matcher": "Bash", "hooks": [exec(arg)]},
                {"matcher": "PowerShell", "hooks": [exec(arg)]},
                {"matcher": "Monitor", "hooks": [exec(arg)]},
            ]),
            _ => json!([{"hooks": [exec(arg)]}]),
        };
        assert_eq!(v["hooks"][event], want, "{event}");
    }
    // `args` right after `command`, where a reader looks for it.
    let keys: Vec<&String> = v["hooks"]["SessionStart"][0]["hooks"][0]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(keys, ["type", "command", "args", "timeout"]);
    assert!(ok(d, &db, &["init", "--hooks"]).contains("hooks already installed"));
}

/// #886: nomd's hooks in the project's `settings.json` or in the user's run
/// from there, and `init --hooks` adds only what no file has. In shell form
/// there, they are told, and the same one here is not moved to exec form:
/// they would be two commands, and Claude Code would run both.
#[test]
fn hooks_in_another_settings_file_are_not_added_again() {
    let read = |path: &Path| -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    };
    for (in_users, shell_form) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("in the user's: {in_users}, shell form: {shell_form}");
        let (dir, user) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let d = dir.path();
        let db = d.join("state.db");
        let claude = d.join(".claude");
        std::fs::create_dir_all(&claude).unwrap();
        let local = claude.join("settings.local.json");
        let config = [("CLAUDE_CONFIG_DIR", user.path().to_str().unwrap())];
        let init = || {
            let out = nomd_env(d, &db, &["init", "--hooks"], "", None, &config);
            assert!(out.status.success(), "{case}");
            String::from_utf8(out.stdout).unwrap()
        };

        // What nomd writes with no other file, moved to the other one, but
        // for the Stop hook.
        assert!(init().contains("hooks installed"), "{case}");
        let mut whole = read(&local);
        let stop = whole["hooks"].as_object_mut().unwrap().remove("Stop");
        if shell_form {
            for (event, arg) in EVENTS.into_iter().filter(|(e, _)| *e != "Stop") {
                for group in whole["hooks"][event].as_array_mut().unwrap() {
                    group["hooks"] =
                        json!([{"type": "command", "command": format!("nomd hook {arg}")}]);
                }
            }
        }
        let folder = if in_users { user.path() } else { &claude };
        let other = folder.join("settings.json");
        let text = whole.to_string();
        std::fs::write(&other, &text).unwrap();
        std::fs::remove_file(&local).unwrap();

        let out = init();
        assert!(out.contains("hooks installed"), "{case}: {out}");
        assert_eq!(out.contains("in shell form"), shell_form, "{case}: {out}");
        assert_eq!(read(&local)["hooks"], json!({"Stop": stop}), "{case}");
        let out = init();
        assert!(out.contains("hooks already installed"), "{case}: {out}");
        assert!(out.contains(other.to_str().unwrap()), "{case}: {out}");

        // The same hooks here too: one command, which stays one.
        std::fs::write(&local, &text).unwrap();
        let out = init();
        assert!(!out.contains("moved to exec form"), "{case}: {out}");
        let mut both = whole["hooks"].clone();
        both["Stop"] = json!(stop);
        assert_eq!(read(&local)["hooks"], both, "{case}");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), text, "{case}");
    }
}

/// #519: a Claude Code older than 2.1.139 does not know `args`, and would
/// run an exec-form hook's `command` alone, `nomd`, through the shell.
/// From a hook (`CLAUDE_PROJECT_DIR`, the event's JSON on stdin) that is
/// the hook of the event the input names, not clap's 2, which would bar
/// the message and keep the agent from stopping. Elsewhere, clap's help
/// as before.
#[test]
fn nomd_alone_from_a_hook_is_the_hook_its_input_names() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    let from_hook = [("CLAUDE_PROJECT_DIR", cwd)];
    let alone = |input: &Value| nomd_env(d, &db, &[], &input.to_string(), None, &from_hook);
    let succeeds = |input: Value| {
        let out = alone(&input);
        assert!(
            out.status.success(),
            "{input}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("{input} ({e}): {text}"))
        }
    };
    let input = |event: &str, more: Value| {
        let mut v = json!({"hook_event_name": event, "session_id": "cc-1", "cwd": cwd});
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    };

    let p = succeeds(input("UserPromptSubmit", json!({"prompt": "look at #1"})));
    assert_eq!(p["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
    assert!(context(&p).contains("Parser drops BOM"), "{p}");
    succeeds(input(
        "PreToolUse",
        json!({"tool_name": "mcp__nomd__show", "tool_input": {"id": 1}, "tool_use_id": "toolu_1"}),
    ));
    let query = |sql: &str| -> i64 {
        let store = open(&db);
        store.connection().query_row(sql, [], |r| r.get(0)).unwrap()
    };
    let calls = "SELECT count(*) FROM tool_calls WHERE tool_use_id = 'toolu_1'";
    assert_eq!(query(calls), 1, "the PreToolUse hook recorded the call");
    succeeds(input("Stop", json!({"stop_hook_active": false})));
    succeeds(input("SessionEnd", json!({"reason": "other"})));
    let ended = "SELECT count(*) FROM sessions WHERE external_id = 'cc-1' AND ended_at IS NOT NULL";
    assert_eq!(query(ended), 1, "the SessionEnd hook ran");

    // Input that names no event of nomd's: clap's message, and 1, which
    // blocks nothing.
    for bad in [
        json!({"session_id": "cc-1"}),
        input("Notification", json!({})),
    ] {
        let out = alone(&bad);
        assert_eq!(out.status.code(), Some(1), "{bad}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Usage"),
            "{bad}"
        );
    }
    // Not from a hook: clap's help and its 2, as before.
    let out = nomd(d, &db, &[], &input("Stop", json!({})).to_string());
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage"));
}

/// The handoff skill's file, as every nomd before #521 wrote it.
const OLD_SKILL: &str = r#"---
name: handoff
description: Record this session's nomd handoff now, before a /clear or a break.
disable-model-invocation: true
---

Record this session's handoff in nomd now: the user is about to clear the
conversation (/clear) or stop, and what is not recorded is lost.

1. Call the nomd tool `record_session`: `summary` is what this session did,
   decided and left unfinished; `next_step` is the concrete next step for
   whoever continues. Include what is still open from the handoffs this
   session received: recording takes them over. Without the tool, run
   `nomd handoff --summary "..." --next "..."`.
2. Next steps that are real work also go in as tasks (`search` first: no
   duplicates).
3. Do not write a handoff file. Then tell the user, in one line, that the
   handoff is recorded and they can run /clear.
"#;

/// #521: the MCP server serves the skill; `init --hooks` writes no file, and
/// takes out the one an earlier nomd wrote, unless it was changed.
#[test]
fn init_hooks_takes_out_the_handoff_skill_file_it_used_to_write() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".claude/skills/handoff");
    let skill = folder.join("SKILL.md");

    assert!(!ok(d, &db, &["init", "--hooks"]).contains("skill"));
    assert!(!d.join(".claude/skills").exists());

    for text in [OLD_SKILL.to_owned(), OLD_SKILL.replace('\n', "\r\n")] {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&skill, text).unwrap();
        let out = ok(d, &db, &["init", "--hooks"]);
        assert!(out.contains("skill file removed"), "{out}");
        assert!(out.contains("/nomd:handoff"), "{out}");
        assert!(!folder.exists());
    }

    // What else is in the folder stays.
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&skill, OLD_SKILL).unwrap();
    std::fs::write(folder.join("more.md"), "mine").unwrap();
    ok(d, &db, &["init", "--hooks"]);
    assert!(!skill.exists() && folder.join("more.md").exists());

    // So does the user's own version.
    std::fs::write(&skill, "mine").unwrap();
    let out = ok(d, &db, &["init", "--hooks"]);
    assert!(out.contains("skill file kept"), "{out}");
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), "mine");
}

#[test]
fn auto_memory_choice_is_respected() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");

    ok(d, &db, &["init", "--hooks", "--keep-auto-memory"]);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert!(v.get("autoMemoryEnabled").is_none(), "{v}");

    // An explicit value is never overwritten.
    std::fs::write(&settings, r#"{"autoMemoryEnabled": true}"#).unwrap();
    ok(d, &db, &["init", "--hooks"]);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v["autoMemoryEnabled"], true);
}

//! What the server answers as an MCP server: its skill, its tools and what
//! they may do, the parameters it takes and refuses, the database it cannot
//! serve; and a whole piece of work through its tools.

use super::*;

/// #521: the handoff skill over MCP (SEP-2640), as a client of the
/// 2026-07-28 revision asks for it: no `initialize`, the version and the
/// client in each request's `_meta`. The client refuses a skill whose file
/// does not match the entry, so what they say is compared here.
#[test]
fn the_handoff_skill_is_served_over_mcp() {
    let (_dir, db) = common::new_db();
    let mut c = Client::start(&db, None, &[]);
    let mut ask = |method: &str, mut params: Value| {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "nomd-test", "version": "0"},
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        c.request(method, params)
    };

    let found = ask("server/discover", json!({}));
    let capabilities = &found["result"]["capabilities"];
    assert!(capabilities["tools"].is_object(), "{found}");
    assert!(capabilities["resources"].is_object(), "{found}");
    assert!(
        capabilities["extensions"]["io.modelcontextprotocol/skills"].is_object(),
        "{found}"
    );

    let uri = "skill://handoff/SKILL.md";
    let listed = ask("skills/list", json!({}));
    let skills = listed["result"]["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 1, "{listed}");
    let skill = &skills[0];
    assert_eq!(skill["uri"], uri);
    let got = ask("skills/get", json!({"uri": uri}));
    assert_eq!(&got["result"]["skill"], skill, "{got}");

    let read = ask("resources/read", json!({"uri": uri}));
    let file = &read["result"]["contents"][0];
    assert_eq!(file["mimeType"], "text/markdown", "{read}");
    let text = file["text"].as_str().unwrap();
    assert!(text.contains("record_session"), "{text}");
    let manifest = &skill["resources"];
    assert_eq!(manifest.as_array().unwrap().len(), 1, "{manifest}");
    assert_eq!(
        manifest[0],
        json!({
            "uri": uri,
            "digest": rmcp::model::sha256_digest(text.as_bytes()),
            "size": text.len()
        })
    );
    // The frontmatter, one `key: value` a line, field by field.
    let head = text
        .strip_prefix("---\n")
        .and_then(|t| t.split_once("\n---\n"))
        .unwrap()
        .0;
    let fields: serde_json::Map<String, Value> = head
        .lines()
        .map(|l| {
            let (key, value) = l.split_once(": ").unwrap();
            let value = match value {
                "true" => json!(true),
                text => json!(text),
            };
            (key.to_owned(), value)
        })
        .collect();
    assert_eq!(skill["frontmatter"], Value::Object(fields));
    assert_eq!(skill["frontmatter"]["disable-model-invocation"], true);

    for method in ["skills/get", "resources/read"] {
        let none = ask(method, json!({"uri": "skill://other/SKILL.md"}));
        assert_eq!(none["error"]["code"], -32602, "{method}: {none}");
    }
    c.close();
}

/// #906: the workflows are the server's prompts, each its text as the owner's
/// message; one saved while the server runs is read at its next use.
#[test]
fn the_workflows_are_served_as_prompts() {
    let (_dir, db) = common::new_db();
    let mut c = Client::start(&db, None, &[]);
    let init = c.initialize();
    let prompts = &init["result"]["capabilities"]["prompts"];
    assert!(prompts.is_object(), "{init}");

    let listed = c.request("prompts/list", json!({}));
    let all = listed["result"]["prompts"].as_array().unwrap();
    let names: Vec<&str> = all.iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["queue", "review"]);
    let what = all[0]["description"].as_str().unwrap();
    assert!(what.starts_with("Empty this project's"), "{what}");

    let mut s = nomd_core::Store::open(&db, nomd_core::Actor::default()).unwrap();
    s.set_workflow("queue", "One subagent an item.\nGo.")
        .unwrap();
    let got = c.request("prompts/get", json!({"name": "queue"}));
    let message = &got["result"]["messages"][0];
    assert_eq!(message["role"], "user", "{got}");
    assert_eq!(message["content"]["text"], "One subagent an item.\nGo.");
    assert_eq!(got["result"]["description"], "One subagent an item.");

    let none = c.request("prompts/get", json!({"name": "nope"}));
    assert_eq!(none["error"]["code"], -32602, "{none}");
    c.close();
}

#[test]
fn full_agent_flow_over_stdio() {
    let (_dir, db) = common::new_db();

    let mut c = Client::start(&db, None, &[]);
    let init = c.initialize();
    let info = &init["result"];
    assert_eq!(info["serverInfo"]["name"], "nomd", "{init}");
    assert!(
        info["instructions"]
            .as_str()
            .unwrap()
            .contains("record_session"),
        "{init}"
    );
    assert!(info["capabilities"]["tools"].is_object(), "{init}");

    let tools = c.request("tools/list", json!({}));
    let mut names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "archive_item",
            "claim",
            "close_handoff",
            "create_item",
            "create_plan",
            "create_rule",
            "create_topic",
            "link",
            "list_items",
            "list_rules",
            "list_topics",
            "md_classify",
            "md_done",
            "md_read",
            "merge_topic",
            "record_session",
            "search",
            "set_brief",
            "set_objective",
            "set_rule_active",
            "set_rule_triggers",
            "set_status",
            "show",
            "start",
            "todo",
            "update_item",
            "update_rule",
            "update_topic"
        ]
    );

    // Writes.
    assert_eq!(
        c.ok(
            "create_item",
            json!({"title": "Write the parser", "priority": 1, "files": ["src/parser.rs"]})
        ),
        "created #1"
    );
    assert_eq!(
        c.ok("create_item", json!({"title": "Ship", "kind": "task"})),
        "created #2"
    );
    c.ok("link", json!({"src": 1, "kind": "blocks", "dst": 2}));
    assert!(
        c.refused("link", json!({"src": 2, "kind": "blocks", "dst": 1}))
            .contains("cycle")
    );
    assert!(
        c.refused("create_item", json!({"title": "x", "kind": "epic"}))
            .contains("expected one of")
    );
    assert!(
        c.refused("set_status", json!({"id": 1, "status": "blocked"}))
            .contains("reason")
    );
    assert!(c.refused("show", json!({"id": 99})).contains("not found"));

    // Reads.
    let todo = c.ok("todo", json!({}));
    assert!(
        todo.contains("Write the parser") && !todo.contains("Ship"),
        "{todo}"
    );
    assert!(c.ok("search", json!({"query": "parsers"})).contains("#1"));
    // A limit (#166): the next N, then how many more. Without arguments at
    // all, as some clients call a tool, the whole list.
    c.ok("create_item", json!({"title": "Write the docs"}));
    let todo = c.ok("todo", json!({"limit": 1}));
    assert!(
        todo.contains("Write the parser") && !todo.contains("Write the docs"),
        "{todo}"
    );
    assert!(todo.contains("... and 1 more\n"), "{todo}");
    // A body that now cites #N with no link (#239): only the new ones.
    let out = c.ok("update_item", json!({"id": 3, "body": "As #1 says."}));
    assert_eq!(out.lines().next(), Some("updated #3"), "{out}");
    assert!(
        out.contains("note: #3 cites #1 (task: Write the parser) with no link"),
        "{out}"
    );
    let out = c.ok(
        "update_item",
        json!({"id": 3, "body": "As #1 says, before #2."}),
    );
    assert!(
        out.contains("cites #2 (task: Ship)") && !out.contains("#1 ("),
        "{out}"
    );
    assert_eq!(
        c.ok("update_item", json!({"id": 3, "priority": 1})),
        "updated #3"
    );
    let resp = c.request("tools/call", json!({"name": "todo"}));
    let all = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        all.contains("Write the docs") && !all.contains("... and"),
        "{resp}"
    );
    c.ok("set_status", json!({"id": 3, "status": "discarded"}));

    // start (#215): the item given, claimed and in progress, shown whole;
    // done on work needs a summary, which ends up in the body.
    let id = c.ok("create_item", json!({"title": "Short job"}));
    let id: i64 = id.trim_start_matches("created #").trim().parse().unwrap();
    let started = c.ok("start", json!({"id": id}));
    assert!(
        started.starts_with(&format!("#{id} -> in_progress, claimed by session-1")),
        "{started}"
    );
    assert!(started.contains("Short job"), "{started}");
    assert!(
        c.refused("set_status", json!({"id": id, "status": "done"}))
            .contains("needs a summary")
    );
    // With the notes taken from it, or why there are none (#236).
    assert!(
        c.refused(
            "set_status",
            json!({"id": id, "status": "done", "summary": "Did it (abc1234)"})
        )
        .contains("no_notes")
    );
    assert!(
        c.refused(
            "set_status",
            json!({"id": id, "status": "done", "summary": "Did it", "notes": "#1", "no_notes": "x"})
        )
        .contains("not both")
    );
    c.ok(
        "set_status",
        json!({"id": id, "status": "done", "summary": "Did it (abc1234)", "no_notes": "a short job"}),
    );
    assert!(
        c.ok("show", json!({"id": id, "full": true}))
            .contains("Done: Did it (abc1234)")
    );

    // Claims carry the session. Claiming an open item starts it.
    let claimed = c.ok("claim", json!({"id": 1}));
    assert!(claimed.starts_with("#1 claimed by session-1"), "{claimed}");
    let shown = c.ok("show", json!({"id": 1}));
    assert!(shown.contains("claimed by: session-1"), "{shown}");
    assert!(shown.contains("file: src/parser.rs"), "{shown}");

    // Tags come from the topics: list them, then register one.
    assert!(
        c.refused("update_item", json!({"id": 1, "add_tags": ["parser"]}))
            .contains("not a topic")
    );
    let topic =
        json!({"name": "Parser", "description": "Lexer, parser and syntax errors of the input"});
    assert!(
        c.refused("create_topic", topic.clone())
            .contains("list_topics")
    );
    let listed = c.ok("list_topics", json!({}));
    assert!(listed.starts_with("topics_version: 1"), "{listed}");
    let mut with_version = topic.clone();
    with_version["seen_version"] = json!(1);
    // The first topic has nothing to be compared with ('imported' marks
    // origin, not a subject), so the judge is not asked.
    assert_eq!(c.ok("create_topic", with_version), "created topic parser");
    // The second is, and the answer says the check did not run (judge off).
    let created = c.ok(
        "create_topic",
        json!({"name": "cli", "seen_version": 2,
               "description": "Command line flags, exit codes and terminal output"}),
    );
    assert!(
        created.starts_with("created topic cli\nnote: the semantic check did not run"),
        "{created}"
    );
    assert_eq!(
        c.ok(
            "update_item",
            json!({"id": 1, "add_tags": ["parser"], "add_files": ["src/parser.rs"]})
        ),
        "updated #1"
    );
    assert_eq!(
        c.ok("update_item", json!({"id": 1, "add_tags": ["parser"]})),
        "#1: nothing changed"
    );
    assert_eq!(
        c.ok(
            "update_item",
            json!({"id": 1, "add_files": ["./src/parser.rs", "src/./parser.rs"]})
        ),
        "#1: nothing changed",
        "the same file, spelled another way (#562)"
    );
    assert_eq!(
        c.ok(
            "update_item",
            json!({"id": 1, "remove_files": ["./src/parser.rs"]})
        ),
        "updated #1"
    );
    assert_eq!(
        c.ok(
            "update_item",
            json!({"id": 1, "remove_files": ["src/parser.rs"]})
        ),
        "#1: nothing changed"
    );
    assert_eq!(
        c.ok("update_item", json!({"id": 1, "remove_tags": ["parser"]})),
        "updated #1"
    );
    // Removals go first: taking a tag off and putting it back changes it.
    assert_eq!(
        c.ok(
            "update_item",
            json!({"id": 1, "remove_tags": ["parser"], "add_tags": ["parser"]})
        ),
        "updated #1"
    );
    // A refusal at a tag writes nothing (#253): not the title, the kind
    // nor the tag taken off before it.
    assert!(
        c.refused(
            "update_item",
            json!({"id": 1, "title": "Write the NEW parser", "kind": "bug",
                   "remove_tags": ["parser"], "add_tags": ["lexer"]})
        )
        .contains("not a topic")
    );
    // Read with list_items: a show here would count as one more pull.
    let parser = c.ok("list_items", json!({"tags": ["parser"]}));
    assert!(
        parser.starts_with("#1    P1 task ")
            && parser.contains("Write the parser")
            && !parser.contains("NEW"),
        "{parser}"
    );

    // Filters by topic: any of them by default, every one with all_tags;
    // one topic may come as plain text under the old name `tag`.
    c.ok("update_item", json!({"id": 2, "add_tags": ["cli"]}));
    let parser = c.ok("list_items", json!({"tag": "parser"}));
    assert!(
        parser.contains("Write the parser") && !parser.contains("Ship"),
        "{parser}"
    );
    let any = c.ok("list_items", json!({"tags": ["parser", "cli"]}));
    assert!(
        any.contains("Write the parser") && any.contains("Ship"),
        "{any}"
    );
    let both = c.ok(
        "list_items",
        json!({"tags": ["parser", "cli"], "all_tags": true}),
    );
    assert!(
        !both.contains("Write the parser") && !both.contains("Ship"),
        "{both}"
    );
    assert!(
        c.ok("search", json!({"query": "parser", "tag": "parser"}))
            .contains("Write the parser")
    );
    assert_eq!(
        c.ok("search", json!({"query": "parser", "tags": ["cli"]})),
        "(no matches)\n"
    );
    // The to-do list by topic (#167). #1, the parser's, is in progress
    // (claimed above): already started, so in its section above the list,
    // not in it (#233, #591).
    let todo = c.ok("todo", json!({"tags": ["parser"]}));
    assert!(
        todo.starts_with("in progress:\n#1 ") && todo.contains("\n\ntodo:\n(nothing)\n"),
        "{todo}"
    );
    assert!(
        c.refused("todo", json!({"tag": "nope"}))
            .contains("not a topic")
    );

    // Rules and handoff.
    assert_eq!(
        c.ok(
            "create_rule",
            json!({"text": "Respond in Portuguese", "always": true})
        ),
        "created rule R1"
    );
    assert!(
        c.ok("list_rules", json!({}))
            .contains("R1 (project) [always]: Respond in Portuguese")
    );
    assert_eq!(
        c.ok(
            "record_session",
            json!({"summary": "Parser started", "next_step": "Finish #1"})
        ),
        "session 1 recorded"
    );
    c.close();

    // A new session (new process) starts from the handoff.
    let mut c = Client::spawn(&db);
    assert_eq!(
        c.ok(
            "set_brief",
            json!({"text": "A parser for config files. Rust."})
        ),
        "brief updated"
    );
    let todo = c.ok("todo", json!({}));
    assert!(
        todo.starts_with(
            "project:\nA parser for config files. Rust.\n\npending handoffs:\nsession 1"
        ),
        "{todo}"
    );
    assert!(
        todo.contains("done: Parser started") && todo.contains("next: Finish #1"),
        "{todo}"
    );
    // The first server ended the session it started when it stopped
    // (#317): the claim went with it, and this session takes the item.
    assert!(
        c.ok("claim", json!({"id": 1}))
            .starts_with("#1 claimed by session-2")
    );
    // Read through todo: recording this session's handoff takes it over.
    c.ok(
        "record_session",
        json!({"summary": "Brief written", "next_step": "Finish #1"}),
    );
    let todo = c.ok("todo", json!({}));
    assert!(
        todo.contains("session 2") && !todo.contains("session 1 "),
        "{todo}"
    );
    assert!(
        c.refused("close_handoff", json!({"id": 1}))
            .contains("already taken over by session 2")
    );
    assert_eq!(
        c.ok("close_handoff", json!({"session": "2"})),
        "handoff of session 2 closed"
    );
    assert!(!c.ok("todo", json!({})).contains("pending handoffs"));
    c.close();

    // What the server wrote is in the database.
    let s = common::open(&db);
    let h = s.handoffs(5).unwrap();
    assert_eq!(h[1].summary.as_deref(), Some("Parser started"));
    assert_eq!(h[1].taken_over_by, Some(2));
    assert!(s.pending_handoffs().unwrap().is_empty());
    let events_with_session: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM events WHERE session_id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(events_with_session >= 8, "{events_with_session}");
    let pulls: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM injections
              WHERE origin = 'pulled' AND target_type = 'item' AND target_id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pulls, 1, "show records a pull");
    // The server's instructions are in the conversation: recorded once
    // for each session it served, at its first call there (#103).
    let told: Vec<(i64, String, String)> = s
        .connection()
        .prepare(
            "SELECT session_id, via, text FROM injections WHERE piece = 'instructions'
              ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let sessions: BTreeSet<i64> = told.iter().map(|t| t.0).collect();
    assert!(!told.is_empty() && sessions.len() == told.len(), "{told:?}");
    for (_, via, text) in &told {
        assert_eq!(via, "MCP instructions");
        assert!(text.starts_with("nomd: this project's memory"), "{text}");
    }
}

#[test]
fn missing_database_fails_loudly_before_serving() {
    let dir = tempfile::tempdir().unwrap();
    let out = common::command(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .arg("mcp")
        .env("NOMD_DB", dir.path().join("nope.db"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "nothing on the protocol channel");
    assert!(String::from_utf8_lossy(&out.stderr).contains("nomd init"));
}

#[test]
fn ids_sent_as_text_are_accepted() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);

    // The schema still says integer.
    let tools = c.request("tools/list", json!({}));
    let claim = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "claim")
        .unwrap();
    assert_eq!(
        claim["inputSchema"]["properties"]["id"]["type"], "integer",
        "{claim}"
    );

    c.ok("create_item", json!({"title": "a"}));
    c.ok("create_item", json!({"title": "b", "parent_id": "#1"}));
    assert!(c.ok("show", json!({"id": "2"})).contains("parent: #1"));
    c.ok("claim", json!({"item": "#2"}));
    c.ok("link", json!({"src": "2", "kind": "related", "dst": 1}));
    let err = c.refused("show", json!({"id": "two"}));
    assert!(err.contains("expected an item id"), "{err}");
    c.close();
}

/// #318: a parameter the tool does not have is refused by name and nothing
/// is written, instead of what it said being dropped behind a success; the
/// misnamed ones with a single reading are taken.
#[test]
fn an_unknown_parameter_is_refused_not_dropped() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);

    // Every tool with parameters says so in its schema.
    let tools = c.request("tools/list", json!({}));
    for t in tools["result"]["tools"].as_array().unwrap() {
        let schema = &t["inputSchema"];
        if schema["properties"]
            .as_object()
            .is_some_and(|p| !p.is_empty())
        {
            assert_eq!(schema["additionalProperties"], json!(false), "{t}");
        }
    }

    c.ok(
        "create_item",
        json!({"title": "Upload fails on 503", "description": "The retry gives up", "file": "src/up.rs"}),
    );
    let show = c.ok("show", json!({"id": 1, "full": true}));
    assert!(
        show.contains("The retry gives up") && show.contains("file: src/up.rs"),
        "{show}"
    );
    let err = c.refused("create_item", json!({"title": "Other", "steps": "1, 2"}));
    assert!(
        err.contains("unknown field `steps`") && err.contains("`body`"),
        "{err}"
    );
    let err = c.refused("show", json!({"id": 2}));
    assert!(err.contains("item 2 not found"), "{err}");

    // In update_item, with where it goes; the fields beside it are not
    // written either.
    for (field, value, instead) in [
        ("status", json!("done"), "set_status"),
        ("tags", json!(["net"]), "add_tags"),
        ("files", json!(["src/a.rs"]), "add_files"),
        ("steps", json!("1, 2"), "`body`"),
    ] {
        let err = c.refused("update_item", json!({"id": 1, "priority": 0, field: value}));
        assert!(
            err.contains(&format!("`{field}`")) && err.contains(instead),
            "{field}: {err}"
        );
    }
    let show = c.ok("show", json!({"id": 1, "full": true}));
    assert!(show.contains("priority: P2"), "{show}");
    c.ok("update_item", json!({"id": 1, "description": "The cause"}));
    let show = c.ok("show", json!({"id": 1, "full": true}));
    assert!(show.contains("The cause"), "{show}");

    // An alternative for the owner too, in a list or as JSON text.
    let choices = json!([{"label": "Yes", "detail": "costs more"}, {"label": "No"}]);
    for choices in [choices.clone(), json!(choices.to_string())] {
        let err = c.refused(
            "set_status",
            json!({"id": 1, "status": "awaiting_owner", "reason": "Retry?", "choices": choices}),
        );
        assert!(
            err.contains("in choices: unknown field `detail`") && err.contains("`text`"),
            "{err}"
        );
    }

    // start takes the item named as the other tools do, not the first of
    // the list.
    c.ok("create_item", json!({"title": "Later", "priority": 4}));
    let out = c.ok("start", json!({"item": 2}));
    assert!(out.starts_with("#2 -> in_progress"), "{out}");
    c.close();
}

#[test]
fn a_database_migrated_under_the_server_is_refused() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    c.ok("create_item", json!({"title": "Before"}));
    {
        let s = common::open(&db);
        s.connection()
            .pragma_update(None, "user_version", nomd_core::db::schema_version() + 1)
            .unwrap();
    }
    let refused = c.refused("create_item", json!({"title": "After"}));
    assert!(refused.contains("restart it"), "{refused}");
    assert!(c.refused("todo", json!({})).contains("newer than"));
    c.close();
}

/// #909: a newer nomd opened the database, its schema the same. The server
/// answers as before, and says so once a session, in the main conversation.
#[test]
fn a_server_older_than_the_nomd_installed_says_so_once_a_session() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn_as(&db, "cc-909");
    let notes = |c: &mut Client, id: &str| {
        let resp = c.request(
            "tools/call",
            json!({
                "name": "todo",
                "arguments": {},
                "_meta": {"claudecode/toolUseId": id}
            }),
        );
        assert!(!answered(&resp).0, "{resp}");
        let blocks = resp["result"]["content"].as_array().unwrap();
        blocks[1..]
            .iter()
            .map(|b| b["text"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let mut s = common::open(&db);
    for session in ["cc-909", "cc-other"] {
        s.start_session(Some(session)).unwrap();
    }
    pre_tool_use(&db, "cc-909", "tu-0", None);
    assert!(notes(&mut c, "tu-0").is_empty());
    // Development builds, as these, do not record themselves.
    assert_eq!(s.newer_nomd("0.0.0").unwrap(), None);

    s.record_nomd("999.0.0").unwrap();
    pre_tool_use(&db, "cc-909", "tu-1", Some("agent-a"));
    assert!(notes(&mut c, "tu-1").is_empty(), "a subagent has no user");
    pre_tool_use(&db, "cc-909", "tu-2", None);
    let told = notes(&mut c, "tu-2");
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("nomd 999.0.0"), "{told:?}");
    assert!(told[0].contains("Reconnect in /mcp"), "{told:?}");
    pre_tool_use(&db, "cc-909", "tu-3", None);
    assert!(notes(&mut c, "tu-3").is_empty());
    // Another session on the same server (after a /clear) is told too.
    pre_tool_use(&db, "cc-other", "tu-4", None);
    assert_eq!(notes(&mut c, "tu-4").len(), 1);
    c.close();
}

/// #661: every tool says what it may do. Codex asks for approval before
/// each call of one that neither only reads nor says it destroys nothing
/// and stays in the project; only a merge of topics, which nothing undoes,
/// is left for it to ask. The tools that ask an external judge say so too:
/// the hint is about the project, by the owner's decision (#805).
#[test]
fn every_tool_is_annotated() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    let tools = c.request("tools/list", json!({}));
    let (mut reads, mut destroys) = (Vec::new(), Vec::new());
    for t in tools["result"]["tools"].as_array().unwrap() {
        let (name, a) = (t["name"].as_str().unwrap(), &t["annotations"]);
        assert_eq!(a["openWorldHint"], json!(false), "{t}");
        if a["readOnlyHint"].as_bool().unwrap() {
            reads.push(name);
        } else if a["destructiveHint"].as_bool().unwrap() {
            destroys.push(name);
        }
    }
    reads.sort_unstable();
    assert_eq!(
        reads,
        [
            "list_items",
            "list_rules",
            "list_topics",
            "search",
            "show",
            "todo"
        ]
    );
    assert_eq!(destroys, ["merge_topic"]);
    c.close();
}

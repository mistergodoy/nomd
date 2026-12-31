//! The tools that read and write items, topics, rules and the archived
//! markdown: what each takes, refuses and answers.

use super::*;

/// #315: models fill optional fields with "". An empty option of
/// set_status is not given, and one given with a status it does not go
/// with is refused by name.
#[test]
fn set_status_reads_an_empty_option_as_not_given() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    c.ok(
        "create_item",
        json!({"title": "Fix the parser", "kind": "bug"}),
    );
    c.ok("create_item", json!({"title": "Ship"}));

    // Blocked with an empty summary: the summary is not there.
    c.ok(
        "set_status",
        json!({"id": 2, "status": "blocked", "reason": "waits for the review", "summary": ""}),
    );
    // A real reason with done is the option out of place, named.
    c.ok("start", json!({"id": 1}));
    let err = c.refused(
        "set_status",
        json!({"id": 1, "status": "done", "summary": "Fixed", "no_notes": "x", "reason": "r"}),
    );
    assert!(
        err.contains("reason is only accepted with status blocked, awaiting_owner or discarded")
            && err.contains("not done"),
        "{err}"
    );
    let err = c.refused(
        "set_status",
        json!({"id": 1, "status": "open", "reason": "r"}),
    );
    assert!(err.contains("reason is only accepted"), "{err}");
    // An empty no_notes beside notes is not a second answer.
    let err = c.refused(
        "set_status",
        json!({"id": 1, "status": "done", "summary": "Fixed", "notes": [2], "no_notes": ""}),
    );
    assert!(
        err.contains("not a note") && !err.contains("not both"),
        "{err}"
    );
    // An empty reason with done closes it.
    c.ok(
        "set_status",
        json!({"id": 1, "status": "done", "summary": "Fixed (abc1234)", "no_notes": "a typo", "reason": ""}),
    );
    assert!(
        c.ok("show", json!({"id": 1, "full": true}))
            .contains("Done: Fixed (abc1234)")
    );
    c.close();
}

/// #316: reviewed with other fields writes them too, in the same write,
/// instead of answering as if it had while dropping them.
#[test]
fn update_item_reviewed_writes_the_other_fields_with_it() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    c.ok(
        "create_item",
        json!({"title": "Review the dependencies", "due": "2026-01-01", "every": 7}),
    );
    c.ok("create_item", json!({"title": "Renew the certificate"}));

    let out = c.ok(
        "update_item",
        json!({"id": 1, "reviewed": true, "body": "Reviewed: all current, see #2.", "priority": 1}),
    );
    assert!(
        out.starts_with("updated #1: reviewed, next due 20"),
        "{out}"
    );
    // The citation check still sees the body written with it.
    assert!(out.contains("note: #1 cites #2"), "{out}");
    let show = c.ok("show", json!({"id": 1, "full": true}));
    assert!(
        show.contains("Reviewed: all current") && show.contains("priority: P1"),
        "{show}"
    );
    assert!(!show.contains("due: 2026-01-01"), "{show}");

    // The date it moves itself: not with due or every, and nothing is
    // written.
    let err = c.refused(
        "update_item",
        json!({"id": 1, "reviewed": true, "due": "2027-01-01", "title": "Other"}),
    );
    assert!(err.contains("not with due or every"), "{err}");
    let err = c.refused(
        "update_item",
        json!({"id": 2, "reviewed": true, "body": "Renewed"}),
    );
    assert!(err.contains("not recurring"), "{err}");
    let show = c.ok("show", json!({"id": 2, "full": true}));
    assert!(!show.contains("Renewed"), "{show}");
    c.close();
}

/// #379: an update_item with no field to change is refused, naming the
/// fields, instead of answering `nothing changed` as if the item were
/// already so. An item that does not exist is still not found.
#[test]
fn update_item_with_nothing_to_change_is_refused() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    c.ok("create_item", json!({"title": "Renew the certificate"}));

    for args in [
        json!({"id": 1}),
        json!({"id": 1, "add_tags": []}),
        json!({"id": 999}),
    ] {
        let err = c.refused("update_item", args.clone());
        assert!(
            err.starts_with("nothing to change: give title, body,") && err.contains("set_status"),
            "{args}: {err}"
        );
    }
    let err = c.refused("update_item", json!({"id": 999, "priority": 1}));
    assert!(err.contains("item 999 not found"), "{err}");
    // A field already so is still an answer.
    assert_eq!(
        c.ok("update_item", json!({"id": 1, "priority": 2})),
        "#1: nothing changed"
    );
    c.close();
}

/// #380: a search limit out of 1 to 100 is refused, as `nomd search
/// --limit` refuses it, instead of being made 1 (0) or 100 with nothing
/// said.
#[test]
fn search_refuses_a_limit_out_of_range() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    c.ok("create_item", json!({"title": "Upload retries"}));
    c.ok("create_item", json!({"title": "Upload queue"}));

    for limit in [0, 101] {
        let err = c.refused("search", json!({"query": "upload", "limit": limit}));
        assert_eq!(
            err,
            format!("limit is 1 to 100 (default 20), not {limit}"),
            "{limit}"
        );
    }
    let all = c.ok("search", json!({"query": "upload"}));
    assert_eq!(all.lines().count(), 2, "{all}");
    assert_eq!(
        c.ok("search", json!({"query": "upload", "limit": 100})),
        all
    );
    let one = c.ok("search", json!({"query": "upload", "limit": 1}));
    assert_eq!(one.lines().count(), 1, "{one}");
    c.close();
}

/// #169: a secret in what the agent writes is refused, without the value.
#[test]
fn secrets_are_refused_without_echoing_them() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    let token = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
    let err = c.refused(
        "create_item",
        json!({"title": "Deploy", "body": format!("push with {token}")}),
    );
    assert!(
        err.contains("the body") && err.contains("GitHub token"),
        "{err}"
    );
    assert!(!err.contains("ghp_"), "{err}");
    let err = c.refused(
        "record_session",
        json!({"summary": "done", "next_step": "login with password=hunter22"}),
    );
    assert!(err.contains("the next step"), "{err}");
    assert!(!err.contains("hunter22"), "{err}");
    c.close();
}

/// #493: `start` shows the item as `show` does (#131). One this
/// conversation already got (a show, or the message's context) comes as
/// what changed since, its own claim included, not whole a second time;
/// the decisions a first show listed are not listed again. One it has not
/// got comes whole.
#[test]
fn start_after_a_show_brings_only_what_changed() {
    use nomd_core::{Kind, LinkKind, NewItem};
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    let bug = s
        .create_item(NewItem {
            body: Some("the body only a whole item has".into()),
            ..NewItem::new(Kind::Bug, "Fix the parser")
        })
        .unwrap();
    let decision = s
        .create_item(NewItem::new(Kind::Decision, "Errors carry the line"))
        .unwrap();
    s.link(decision, LinkKind::Related, bug).unwrap();
    let docs = s
        .create_item(NewItem {
            body: Some("the docs body".into()),
            ..NewItem::new(Kind::Task, "Write the docs")
        })
        .unwrap();
    drop(s);
    let mut c = Client::spawn_as(&db, "conv-493");

    let shown = c.ok("show", json!({"id": bug}));
    assert!(
        shown.contains("the body only") && shown.contains(&format!("related to #{bug}")),
        "{shown}"
    );
    let started = c.ok("start", json!({"id": bug}));
    assert!(
        started.starts_with(&format!("#{bug} -> in_progress, claimed by ")),
        "{started}"
    );
    assert!(
        started.contains("changed since you got it")
            && started.contains("status: open -> in_progress"),
        "{started}"
    );
    assert!(!started.contains("the body only"), "whole again: {started}");
    assert!(!started.contains("related to"), "listed again: {started}");

    // Not got yet: whole, with what a claim brings.
    let fresh = c.ok("start", json!({"id": docs}));
    assert!(fresh.contains("the docs body"), "{fresh}");
    // full still brings the whole item.
    assert!(
        c.ok("show", json!({"id": bug, "full": true}))
            .contains("the body only")
    );
    c.close();
}

/// #708: where nomd's hooks are installed, a command trigger adds the one on
/// shell commands itself, once, and nothing else: the file's other content
/// and its byte order mark stay. A file it cannot merge into is left as it
/// is, and the answer says why; the rule stands.
#[test]
fn a_command_trigger_adds_the_hook_on_shell_commands() {
    let (dir, db) = common::new_db();
    let claude = dir.path().join(".claude");
    let local = claude.join("settings.local.json");
    std::fs::create_dir_all(&claude).unwrap();
    let start = json!({"hooks": [{"type": "command", "command": "nomd",
                                  "args": ["hook", "session-start"]}]});
    let mine = json!({"matcher": "Edit", "hooks": [{"type": "command", "command": "mine"}]});
    let before = json!({"model": "opus", "hooks": {"SessionStart": [start], "PreToolUse": [mine]}});
    std::fs::write(&local, format!("\u{feff}{before}")).unwrap();

    let mut c = Client::spawn(&db);
    let rule = json!({"text": "Tag by hand", "when_command": ["git tag*"]});
    c.ok("create_rule", json!({"text": "Words", "when": ["tag"]}));
    assert_eq!(
        std::fs::read_to_string(&local).unwrap(),
        format!("\u{feff}{before}"),
        "words need no hook"
    );
    let said = c.ok("create_rule", rule.clone());
    assert!(
        said.contains("nomd added it: Claude Code (PreToolUse on Bash, PowerShell, Monitor) in "),
        "{said}"
    );
    let raw = std::fs::read_to_string(&local).unwrap();
    let after: Value = serde_json::from_str(raw.strip_prefix('\u{feff}').unwrap()).unwrap();
    let mut expected = before;
    for tool in ["Bash", "PowerShell", "Monitor"] {
        expected["hooks"]["PreToolUse"]
            .as_array_mut()
            .unwrap()
            .push(
                json!({"matcher": tool, "hooks": [{"type": "command", "command": "nomd",
                         "args": ["hook", "pre-tool-use"], "timeout": 30}]}),
            );
    }
    assert_eq!(after, expected);
    assert_eq!(c.ok("create_rule", rule), "created rule R3");
    assert_eq!(std::fs::read_to_string(&local).unwrap(), raw, "once");

    // The hooks in the project's shared file, and a local one nomd cannot
    // merge into.
    let shared = json!({"hooks": {"SessionStart": [start]}}).to_string();
    std::fs::write(claude.join("settings.json"), shared).unwrap();
    std::fs::write(&local, "{\"hooks\":").unwrap();
    let said = c.ok(
        "set_rule_triggers",
        json!({"id": 1, "when_command": ["git push*"]}),
    );
    assert!(
        said.contains("will not fire")
            && said.contains("nomd could not add it now")
            && said.contains("is not valid JSON"),
        "{said}"
    );
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "{\"hooks\":");
    c.close();
}

/// #256: a command trigger needs the hook on shell commands, which an
/// install from before #688 lacks if no rule had one (#202). Where nomd's start hook is
/// not installed, nothing is added to the settings (#708). Without it (or with it
/// on Bash only, #264), create_rule and set_rule_triggers say so, in the
/// CLI's words; with it, or with words only, nothing is added.
#[test]
fn a_command_trigger_without_the_hook_on_shell_commands_says_so() {
    let (dir, db) = common::new_db();
    let settings = dir.path().join(".claude").join("settings.local.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    // What `init --hooks` wrote before #688 with no rule on commands.
    let pre_tool_use = |groups: Value| {
        std::fs::write(
            &settings,
            json!({"hooks": {"PreToolUse": groups}}).to_string(),
        )
        .unwrap();
    };
    // Exec form (#519); `shell_group`, the shell form of the installs
    // before it.
    let group = |matcher: &str| {
        json!({"matcher": matcher,
               "hooks": [{"type": "command", "command": "nomd", "args": ["hook", "pre-tool-use"]}]})
    };
    let shell_group = |matcher: &str| {
        json!({"matcher": matcher,
               "hooks": [{"type": "command", "command": "nomd hook pre-tool-use"}]})
    };
    pre_tool_use(json!([group("mcp__nomd__.*")]));
    let note = "note: this command trigger will not fire: the hook that runs before shell \
                commands is not installed here (a PreToolUse on mcp__nomd__ tools is another \
                hook). Missing: PreToolUse on Bash, PowerShell, Monitor: run \
                `nomd init --hooks` to add it";

    let mut c = Client::spawn(&db);

    let created = c.ok(
        "create_rule",
        json!({"text": "Write the release notes by hand", "when_command": ["git tag*"]}),
    );
    assert_eq!(created, format!("created rule R1\n{note}"));
    let words = c.ok(
        "create_rule",
        json!({"text": "Answer in Portuguese", "when": ["resposta"]}),
    );
    assert_eq!(words, "created rule R2", "words need no hook");
    let set = c.ok(
        "set_rule_triggers",
        json!({"id": 2, "when": ["resposta"], "when_command": ["gh pr*"]}),
    );
    assert_eq!(
        set,
        format!("R2 comes with: \"resposta\", `gh pr*`\n{note}")
    );
    // The text changes and the triggers stay (#717).
    assert_eq!(
        c.ok("update_rule", json!({"id": 2, "text": "A new text"})),
        "updated R2"
    );
    assert_eq!(
        c.ok("update_rule", json!({"id": 2, "text": "A new text"})),
        "R2: nothing changed"
    );
    assert!(
        c.refused("update_rule", json!({"id": 2}))
            .contains("nothing to change")
    );
    let listed = c.ok("list_rules", json!({}));
    assert!(
        listed.contains(": A new text\n    comes with: "),
        "{listed}"
    );
    // Words on an always rule never bring it: said (#604).
    let unused = "note: R2 is always injected";
    let said = c.ok("update_rule", json!({"id": 2, "always": true}));
    assert!(said.contains(unused), "{said}");
    let said = c.ok("set_rule_triggers", json!({"id": 2, "when": ["resposta"]}));
    assert!(said.contains(unused), "{said}");
    let said = c.ok(
        "set_rule_triggers",
        json!({"id": 2, "when_command": ["gh pr*"]}),
    );
    assert!(!said.contains(unused), "{said}");
    c.ok("update_rule", json!({"id": 2, "always": false}));
    let none = c.ok("set_rule_triggers", json!({"id": 2}));
    assert_eq!(none, "R2: no triggers, it comes by search only");
    // #332: a pattern that never matches a command is refused.
    let err = c.refused(
        "set_rule_triggers",
        json!({"id": 2, "when_command": ["gh pr create* | tee x"]}),
    );
    assert!(
        err.contains("trigger `gh pr create* | tee x` never matches"),
        "{err}"
    );

    // An install from before #264, on Bash only: a command run with
    // PowerShell would pass without its rules, so the note stays.
    pre_tool_use(json!([shell_group("mcp__nomd__.*"), shell_group("Bash")]));
    let set = c.ok(
        "set_rule_triggers",
        json!({"id": 2, "when_command": ["gh pr*"]}),
    );
    assert_eq!(set, format!("R2 comes with: `gh pr*`\n{note}"));

    // Every tool in shell form, as `init --hooks` wrote it before #519: the
    // hook is there.
    pre_tool_use(json!([
        shell_group("mcp__nomd__.*"),
        shell_group("Bash"),
        shell_group("PowerShell"),
        shell_group("Monitor")
    ]));
    let set = c.ok(
        "set_rule_triggers",
        json!({"id": 2, "when_command": ["gh pr create*"]}),
    );
    assert_eq!(set, "R2 comes with: `gh pr create*`");

    // `init --hooks` again: the hook on shell commands is there, for every
    // tool that runs one, and the server sees it without a restart.
    pre_tool_use(json!([
        group("mcp__nomd__.*"),
        group("Bash"),
        group("PowerShell"),
        group("Monitor")
    ]));
    let created = c.ok(
        "create_rule",
        json!({"text": "Bump the version first", "when_command": ["cargo publish*"]}),
    );
    assert_eq!(created, "created rule R3");
    let set = c.ok(
        "set_rule_triggers",
        json!({"id": 1, "when_command": ["git tag*", "gh release*"]}),
    );
    assert_eq!(set, "R1 comes with: `git tag*`, `gh release*`");

    // #375: the same file with a byte order mark (`Set-Content -Encoding
    // UTF8` in PowerShell 5.1), which Claude Code reads: the hook is there.
    let groups = json!([
        group("mcp__nomd__.*"),
        group("Bash"),
        group("PowerShell"),
        group("Monitor")
    ]);
    std::fs::write(
        &settings,
        format!("\u{feff}{}", json!({"hooks": {"PreToolUse": groups}})),
    )
    .unwrap();
    let set = c.ok(
        "set_rule_triggers",
        json!({"id": 1, "when_command": ["git tag*"]}),
    );
    assert_eq!(set, "R1 comes with: `git tag*`");
    c.close();
}

/// #635 over MCP: start without an id takes from the list todo shows with
/// the same options: tags by a topic's name or alias, past the worktree's
/// focus; an unknown word refused with the nearest topics; the focus
/// without them, all_topics past it; with review, tags keep the work in
/// review of a topic. The filters are refused with an id, and all_topics
/// with review, which does not follow the focus.
#[test]
fn start_by_topic_over_mcp() {
    let (dir, db) = common::new_db();
    let mut s = common::open(&db);
    common::parser_and_cli(&mut s);
    for (title, tags) in [
        ("Write the README", vec![]),
        ("Add --json", vec!["cli"]),
        ("Write the lexer", vec!["parser"]),
        ("Parse the flags", vec!["parser"]),
    ] {
        let mut new = nomd_core::NewItem::new(nomd_core::Kind::Task, title);
        new.tags = tags.into_iter().map(str::to_owned).collect();
        s.create_item(new).unwrap();
    }
    s.set_review_kinds(&[nomd_core::Kind::Task]).unwrap();
    s.start_session(Some("cc-a")).unwrap();
    s.start_session(Some("cc-b")).unwrap();
    drop(s);
    // This worktree works on the cli, as `nomd focus` run here sets it.
    focus_on_the_cli(dir.path(), &db);

    let mut a = Client::spawn_as(&db, "cc-a");
    // Tags pass over the focus, by name or alias (`tag`, one string).
    let r = a.ok("start", json!({"tags": ["parser"]}));
    assert!(r.starts_with("#3 -> in_progress"), "{r}");
    let r = a.ok("start", json!({"tag": "grammar"}));
    assert!(r.starts_with("#4 -> in_progress"), "{r}");
    let err = a.refused("start", json!({"tags": ["parsr"]}));
    assert!(
        err.contains("'parsr' is not a topic") && err.contains("Did you mean 'parser'"),
        "{err}"
    );
    let err = a.refused("start", json!({"tags": ["parser"]}));
    assert!(
        err.contains("nothing to do in the topics given (parser)"),
        "{err}"
    );
    let err = a.refused("start", json!({"id": 1, "tags": ["cli"]}));
    assert!(err.contains("leave them out with id"), "{err}");
    let err = a.refused("start", json!({"review": true, "all_topics": true}));
    assert!(err.contains("which review does not follow"), "{err}");
    // Without tags, the focus; then past it.
    let r = a.ok("start", json!({}));
    assert!(r.starts_with("#2 -> in_progress"), "{r}");
    let err = a.refused("start", json!({}));
    assert!(
        err.contains("nothing to do in this worktree's focus (cli)")
            && err.contains("outside the focus: 1 more"),
        "{err}"
    );
    let r = a.ok("start", json!({"all_topics": true}));
    assert!(r.starts_with("#1 -> in_progress"), "{r}");
    for id in [2, 3] {
        a.ok("set_status", submission(id));
    }
    a.close();

    // Another conversation reviews: tags keep the work in review of a
    // topic, #2, the first in review, left for later.
    let mut b = Client::spawn_as(&db, "cc-b");
    let r = b.ok("start", json!({"review": true, "tags": ["grammar"]}));
    assert!(r.starts_with("#3 in review"), "{r}");
    let err = b.refused("start", json!({"review": true, "tags": ["parser"]}));
    assert!(
        err.contains("nothing to review in the topics given (parser)"),
        "{err}"
    );
    let r = b.ok("start", json!({"review": true}));
    assert!(r.starts_with("#2 in review"), "{r}");
    b.close();
}

/// #320: the conversion of an archived markdown file by the three md_*
/// tools: the inventory, a skim that counts as no reading, the
/// classification that comes before any part, the parts, and the two ways
/// to close (force converts with parts unread, keep puts the file back).
/// The first file is one long line of words with non-breaking spaces, which
/// a skim panicked on (#272).
#[test]
fn archived_markdown_is_converted_over_mcp() {
    let (dir, db) = common::new_db();
    let long: String = (0..4000).map(|n| format!("word{n}\u{a0}")).collect();
    let guide = "# Guide\n\nHow to install it.\n";
    std::fs::write(dir.path().join("RULES.md"), &long).unwrap();
    std::fs::write(dir.path().join("GUIDE.md"), guide).unwrap();
    let mut s = common::open(&db);
    let found = nomd_core::mdarchive::scan(&s, dir.path(), &[]).unwrap();
    let archive = s.md_archive_dir().unwrap();
    let rows = nomd_core::mdarchive::archive(&mut s, dir.path(), &archive, &found).unwrap();
    let id = |path: &str| rows.iter().find(|a| a.row.path == path).unwrap().row.id;
    let (rules, people) = (id("RULES.md"), id("GUIDE.md"));
    let file = |id: i64| {
        let f = common::open(&db).md_file(id).unwrap();
        (f.status, f.note, f.parts_read.len())
    };
    drop(s);
    assert!(!dir.path().join("RULES.md").exists() && !dir.path().join("GUIDE.md").exists());

    let mut c = Client::spawn(&db);
    let r = c.ok("md_read", json!({}));
    assert!(r.contains("RULES.md") && r.contains("GUIDE.md"), "{r}");
    let err = c.refused("md_read", json!({"id": 99}));
    assert!(err.contains("md #99 is not in the inventory"), "{err}");

    // Nothing is read before every file is classified; a skim is free.
    let err = c.refused("md_read", json!({"id": rules}));
    assert!(err.contains("until every file is classified"), "{err}");
    let r = c.ok("md_read", json!({"id": rules, "skim": true}));
    assert!(
        r.contains("word0\u{a0}") && r.contains("skim only, not counted as read"),
        "{r}"
    );
    let err = c.refused(
        "md_classify",
        json!({"id": rules, "category": "misc", "summary": "words"}),
    );
    assert!(err.contains("one of rules, decisions, todo"), "{err}");
    let r = c.ok(
        "md_classify",
        json!({"id": rules, "category": " Rules ", "summary": "words"}),
    );
    assert_eq!(r, format!("md #{rules}: rules"));
    c.ok(
        "md_classify",
        json!({"id": people, "category": "other", "summary": "for people"}),
    );

    // Part 1 without part; the file of a later step waits.
    let r = c.ok("md_read", json!({"id": rules}));
    assert!(
        r.starts_with(&format!("md #{rules} RULES.md, part 1 of ")),
        "{r}"
    );
    // Another session converts it now (#422): refused, unless taken over.
    {
        let mut other = common::open(&db);
        let session = other.start_session(Some("another")).unwrap();
        other.set_session(Some(session));
        other.md_take_over(&archive, rules, 1).unwrap();
    }
    // A reading refused takes nothing over (#781).
    let err = c.refused(
        "md_read",
        json!({"id": rules, "part": 99, "take_over": true}),
    );
    assert!(err.contains("ask for 1 to"), "{err}");
    let err = c.refused("md_read", json!({"id": rules, "part": 2}));
    assert!(err.contains("take_over: true"), "{err}");
    let r = c.ok(
        "md_read",
        json!({"id": rules, "part": 2, "take_over": true}),
    );
    assert!(
        r.starts_with(&format!("md #{rules} RULES.md, part 2 of ")),
        "{r}"
    );
    let err = c.refused("md_read", json!({"id": people}));
    assert!(err.contains("comes in a later step"), "{err}");

    // Parts unread: refused, and force closes it as converted, archived.
    let err = c.refused("md_done", json!({"id": rules, "note": "rules R1-R3"}));
    assert!(err.contains("not read; read them, or force"), "{err}");
    assert_eq!(file(rules), (MdStatus::Pending, None, 2));
    let r = c.ok(
        "md_done",
        json!({"id": rules, "note": "rules R1-R3", "force": true}),
    );
    assert_eq!(r, format!("md #{rules}: converted"));
    assert_eq!(
        file(rules),
        (MdStatus::Converted, Some("rules R1-R3".into()), 2)
    );
    assert!(!dir.path().join("RULES.md").exists());

    // Read whole, it needs a note; keep puts it back, once.
    c.ok("md_read", json!({"id": people}));
    let err = c.refused("md_done", json!({"id": people}));
    assert!(err.contains("say in a line what the file became"), "{err}");
    let r = c.ok(
        "md_done",
        json!({"id": people, "keep": true, "note": "for people"}),
    );
    assert!(
        r.starts_with(&format!("md #{people}: put back at GUIDE.md")),
        "{r}"
    );
    assert_eq!(
        file(people),
        (MdStatus::Restored, Some("for people".into()), 1)
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("GUIDE.md")).unwrap(),
        guide
    );
    let err = c.refused("md_done", json!({"id": people, "keep": true}));
    assert!(err.contains("was already put back"), "{err}");
    c.close();
}

/// #320: a rule is turned off and on again by `active`, and refused when it
/// is so already or there is none.
#[test]
fn a_rule_is_turned_off_and_on_over_mcp() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    c.ok("create_rule", json!({"text": "Write tests first"}));

    let err = c.refused("set_rule_active", json!({"id": 1, "active": true}));
    assert!(err.contains("rule 1 is already active"), "{err}");
    assert_eq!(
        c.ok("set_rule_active", json!({"id": 1, "active": false})),
        "R1 deactivated"
    );
    let r = c.ok("list_rules", json!({}));
    assert!(!r.contains("Write tests first"), "{r}");
    let r = c.ok("list_rules", json!({"include_inactive": true}));
    assert!(
        r.contains("Write tests first") && r.contains("inactive"),
        "{r}"
    );
    assert_eq!(
        c.ok("set_rule_active", json!({"id": 1, "active": true})),
        "R1 activated"
    );
    let r = c.ok("list_rules", json!({}));
    assert!(r.contains("Write tests first"), "{r}");
    let err = c.refused("set_rule_active", json!({"id": 9, "active": false}));
    assert!(err.contains("rule 9 not found"), "{err}");
    c.close();
}

/// #320: a topic's description and aliases change, the description only by
/// who read the current topics; merged, its items and aliases go to the
/// topic that stays.
#[test]
fn a_topic_is_changed_and_merged_over_mcp() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    for (name, description) in [
        ("parser", "Lexer, parser and syntax errors of the input"),
        ("cli", "Command line flags, exit codes and terminal output"),
    ] {
        common::topic(&mut s, name, description);
    }
    let mut item = nomd_core::NewItem::new(nomd_core::Kind::Task, "Write the lexer");
    item.tags = vec!["parser".into()];
    s.create_item(item).unwrap();
    let seen = s.list_topics().unwrap().0;
    drop(s);
    let topic = |name: &str| {
        common::open(&db)
            .list_topics()
            .unwrap()
            .1
            .into_iter()
            .find(|t| t.name == name)
    };

    let mut c = Client::spawn(&db);
    let description = "Tokens, grammar and syntax errors of the source files";
    let err = c.refused(
        "update_topic",
        json!({"name": "parser", "description": description}),
    );
    assert!(err.contains("read the current topics first"), "{err}");
    let r = c.ok(
        "update_topic",
        json!({"name": "parser", "description": description, "seen_version": seen,
               "add_aliases": ["lexing", "scanner"]}),
    );
    assert!(r.starts_with("updated topic parser"), "{r}");
    let r = c.ok(
        "update_topic",
        json!({"name": "parser", "remove_aliases": ["scanner"]}),
    );
    assert!(r.starts_with("updated topic parser"), "{r}");
    let t = topic("parser").unwrap();
    assert_eq!(t.description, description);
    assert_eq!(t.aliases, ["lexing"]);
    let r = c.ok("update_topic", json!({"name": "parser"}));
    assert_eq!(r, "parser: nothing changed");
    let err = c.refused(
        "update_topic",
        json!({"name": "nope", "add_aliases": ["x"]}),
    );
    assert!(err.contains("no topic 'nope'"), "{err}");

    let err = c.refused("merge_topic", json!({"from": "parser", "into": "nope"}));
    assert!(err.contains("no topic 'nope'"), "{err}");
    let err = c.refused("merge_topic", json!({"from": "cli", "into": "cli"}));
    assert!(err.contains("into a different one"), "{err}");
    assert_eq!(
        c.ok("merge_topic", json!({"from": "parser", "into": "cli"})),
        "merged parser into cli (1 item(s) retagged)"
    );
    assert!(topic("parser").is_none());
    let mut aliases = topic("cli").unwrap().aliases;
    aliases.sort();
    assert_eq!(aliases, ["lexing", "parser"]);
    let r = c.ok("show", json!({"id": 1, "full": true}));
    assert!(r.contains("tags: cli\n"), "{r}");
    c.close();
}

/// #320: claim with release gives up this session's own claim, not another
/// one's, and the item is free for the next.
#[test]
fn a_claim_is_released_by_its_session_alone_over_mcp() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    s.create_item(nomd_core::NewItem::new(nomd_core::Kind::Task, "Ship"))
        .unwrap();
    s.start_session(Some("cc-a")).unwrap();
    s.start_session(Some("cc-b")).unwrap();
    drop(s);
    let mut a = Client::spawn_as(&db, "cc-a");
    let mut b = Client::spawn_as(&db, "cc-b");

    let err = a.refused("claim", json!({"id": 1, "release": true}));
    assert!(err.contains("item 1 is not claimed"), "{err}");
    a.ok("claim", json!({"id": 1}));
    let err = b.refused("claim", json!({"id": 1, "release": true}));
    assert!(
        err.contains("item 1 is claimed by session-1, not session-2"),
        "{err}"
    );
    assert_eq!(
        a.ok("claim", json!({"id": 1, "release": true})),
        "#1 released"
    );
    let r = b.ok("claim", json!({"id": 1}));
    assert!(r.starts_with("#1 claimed by session-2"), "{r}");
    a.close();
    b.close();
}

/// #320: update_item gives and takes the due date, its period and the
/// parent; one refused leaves the item as it was.
#[test]
fn update_item_changes_the_due_date_and_the_parent_over_mcp() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    for title in ["Release", "Renew the certificate"] {
        c.ok("create_item", json!({"title": title}));
    }
    let item = || {
        let i = common::open(&db).get_item(2).unwrap();
        (i.due, i.every, i.parent_id)
    };
    c.ok(
        "update_item",
        json!({"id": 2, "due": "2030-01-31", "every": 30, "parent_id": 1}),
    );
    let set = (Some("2030-01-31".to_owned()), Some(30), Some(1));
    assert_eq!(item(), set);

    let err = c.refused(
        "update_item",
        json!({"id": 2, "due": "tomorrow", "clear_parent": true}),
    );
    assert!(err.contains("YYYY-MM-DD"), "{err}");
    let err = c.refused(
        "update_item",
        json!({"id": 2, "parent_id": 1, "clear_parent": true}),
    );
    assert!(err.contains("either parent_id or clear_parent"), "{err}");
    assert_eq!(item(), set);

    c.ok("update_item", json!({"id": 2, "every": 0}));
    assert_eq!(item(), (set.0.clone(), None, Some(1)));
    c.ok("update_item", json!({"id": 2, "clear_parent": true}));
    assert_eq!(item(), (set.0, None, None));
    c.ok("update_item", json!({"id": 2, "every": 30}));
    // The date cleared takes its period with it.
    c.ok("update_item", json!({"id": 2, "due": ""}));
    assert_eq!(item(), (None, None, None));
    c.close();
}

/// #520: `list_items` gives the first 100 unless asked otherwise, and says
/// how many more there are and how to see them.
#[test]
fn list_items_is_cut_and_says_so() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    for n in 1..=103 {
        s.create_item(nomd_core::NewItem::new(
            nomd_core::Kind::Task,
            format!("Step {n}"),
        ))
        .unwrap();
    }
    drop(s);
    let mut c = Client::spawn(&db);
    let how = " (filter by status, kind or tags; limit: 0 lists all)\n";
    let list = c.ok("list_items", json!({}));
    assert_eq!(list.lines().count(), 101, "{list}");
    assert!(list.ends_with(&format!("... and 3 more{how}")), "{list}");
    let list = c.ok("list_items", json!({"limit": 2}));
    assert!(list.ends_with(&format!("... and 101 more{how}")), "{list}");
    for limit in [0, 103] {
        let list = c.ok("list_items", json!({"limit": limit}));
        assert_eq!(list.lines().count(), 103, "{list}");
        assert!(!list.contains(" more"), "{list}");
    }
    c.close();
}

/// #711: a discard takes its reason, shown with the item; and a topic
/// refused for its version says that creations go one at a time.
#[test]
fn a_discard_takes_a_reason_and_a_topic_refusal_says_one_at_a_time() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    c.ok("create_item", json!({"title": "Fix the parser"}));
    c.ok(
        "set_status",
        json!({"id": 1, "status": "discarded", "reason": "the code already does it"}),
    );
    let show = c.ok("show", json!({"id": 1, "full": true, "history": true}));
    assert!(
        show.contains("why discarded: the code already does it")
            && show.contains("review_note: - -> the code already does it"),
        "{show}"
    );
    let err = c.refused(
        "create_topic",
        json!({"name": "net", "seen_version": 0,
               "description": "Networking: uploads, retries, HTTP errors and timeouts."}),
    );
    assert!(err.contains("one at a time, not in parallel"), "{err}");
    c.close();
}

/// #859: archive_item takes a closed item out of the lists, and back with
/// undo, as `nomd archive` does; an open one, or one archived already, is
/// refused.
#[test]
fn a_closed_item_is_archived_and_taken_back_over_mcp() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    s.create_item(nomd_core::NewItem::new(nomd_core::Kind::Task, "Ship"))
        .unwrap();
    drop(s);
    let mut c = Client::spawn(&db);
    let err = c.refused("archive_item", json!({"id": 1}));
    assert!(
        err.contains("item 1 is open: only done or discarded items can be archived"),
        "{err}"
    );
    let err = c.refused("archive_item", json!({"id": 1, "undo": true}));
    assert!(err.contains("item 1 is not archived"), "{err}");
    c.ok("set_status", json!({"id": 1, "status": "discarded"}));

    let closed = json!({"status": ["discarded"]});
    assert_eq!(c.ok("archive_item", json!({"id": 1})), "#1 archived");
    assert!(!c.ok("list_items", closed.clone()).contains("Ship"));
    assert!(c.ok("search", json!({"query": "ship"})).contains("#1"));
    let err = c.refused("archive_item", json!({"id": 1}));
    assert!(err.contains("item 1 is already archived"), "{err}");
    assert_eq!(
        c.ok("archive_item", json!({"id": 1, "undo": true})),
        "#1 is no longer archived"
    );
    assert!(c.ok("list_items", closed).contains("Ship"));
    c.close();
}

/// #905: a plan and its steps in one call, or nothing.
#[test]
fn create_plan_records_the_steps_in_order() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    let refused = c.refused(
        "create_plan",
        json!({"title": "P", "body": "Why", "steps": [{"title": "a", "after": [1]}]}),
    );
    assert!(refused.contains("step 1: after: 1 is not"), "{refused}");
    let made = c.ok(
        "create_plan",
        json!({"title": "The plan", "body": "Why", "priority": 1, "steps": [
            {"title": "One", "files": "src/a.rs"},
            {"title": "Two", "body": "As in #1"},
            {"title": "Apart", "after": []},
        ]}),
    );
    // Nothing of the refused one stayed, and a step citing its own plan
    // needs no link.
    assert_eq!(
        made,
        "created #1, the plan, and its steps:\n#2 One\n#3 Two\n#4 Apart"
    );
    let two = c.ok("show", json!({"id": 3}));
    assert!(
        two.contains("priority: P1") && two.contains("parent: #1"),
        "{two}"
    );
    assert!(two.contains("#2 task blocks this: One"), "{two}");
    assert!(c.ok("show", json!({"id": 2})).contains("src/a.rs"));
    assert!(c.ok("start", json!({})).contains("#2 One"));
    c.close();
}

/// #920: a step dropped from the middle of a plan lets the next one go while
/// the one before it is not done; the answer says so, with the link that keeps
/// the order, and says nothing once it is there.
#[test]
fn discarding_a_step_says_what_no_longer_waits() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    let steps = ["One", "Two", "Three", "Four"].map(|t| json!({"title": t}));
    c.ok(
        "create_plan",
        json!({"title": "The plan", "body": "Why", "steps": steps}),
    );
    c.ok("start", json!({"id": 2}));
    let link = json!({"src": 2, "kind": "blocks", "dst": 4});
    assert_eq!(
        c.ok(
            "set_status",
            json!({"id": 3, "status": "discarded", "reason": "nothing to copy"})
        ),
        "#3 -> discarded\nnote: #4 no longer waits on #2, as it did through #3. To keep that \
         order: link {\"src\": 2, \"kind\": \"blocks\", \"dst\": 4}"
    );
    c.ok("link", link);
    assert!(!c.ok("todo", json!({})).contains("P2 task open"));
    // The reason given later changes nothing of what waits, nor does the last
    // step, which nothing waits on.
    for id in [3, 5] {
        assert_eq!(
            c.ok(
                "set_status",
                json!({"id": id, "status": "discarded", "reason": "not needed"})
            ),
            format!("#{id} -> discarded")
        );
    }
    c.close();
}

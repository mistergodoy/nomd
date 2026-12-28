use super::*;

use crate::web::i18n;
use crate::web::tests::{get, pull, store, topic};

/// The rows of the session's log about item `id`, in order.
fn log_rows(body: &str, id: i64) -> Vec<&str> {
    let log = &body[body.find("<section id=\"log\">").expect(body)..];
    log.split("<tr")
        .skip(1)
        .map(|r| &r[..r.find("</tr>").unwrap_or(r.len())])
        .filter(|r| r.contains(&format!("href=\"/item/{id}\"")))
        .collect()
}

const MISS: &str = "<span class=\"badge oc-miss\">miss</span>";

/// The miss badge goes on the main conversation's pull (#428): a
/// subagent's pull before it is no miss, as in the metrics, and an item
/// only a subagent pulled is not missed at all.
#[test]
fn miss_badge_skips_a_subagents_pull() {
    let mut s = store();
    let sid = s.actor().session_id.unwrap();
    s.set_agent(Some("a1".into()));
    pull(&mut s, 2, "MCP show", "#2 Use SQLite for state");
    pull(&mut s, 1, "MCP show", "#1 Write the parser");
    s.set_agent(None);
    pull(&mut s, 2, "MCP show", "#2 Use SQLite for state");

    let b = get(&s, &format!("/session/{sid}")).body;
    assert!(
        b.contains("Missed</dt><dd><a href=\"/item/2\">#2</a></dd>"),
        "{b}"
    );
    let rows = log_rows(&b, 2);
    assert_eq!(rows.len(), 2, "{rows:#?}");
    assert!(rows[0].contains("(subagent a1)"), "{}", rows[0]);
    assert!(!rows[0].contains(MISS), "the subagent's: {}", rows[0]);
    assert!(rows[1].contains("<td>MCP show</td>"), "{}", rows[1]);
    assert!(rows[1].contains(MISS), "the main one's: {}", rows[1]);
    // #1: a subagent's pull only.
    let rows = log_rows(&b, 1);
    assert_eq!(rows.len(), 1, "{rows:#?}");
    assert!(!rows[0].contains(MISS), "{}", rows[0]);
    assert_eq!(b.matches(MISS).count(), 1, "{b}");
}

/// A miss that is a change (the main conversation worked on the item
/// before it was given) has the badge on the change's row (#428): not on
/// the title line a later claim listed the item in, nor on a pull of it
/// after the change.
#[test]
fn miss_badge_goes_on_the_change_not_a_later_title_line() {
    let mut s = store();
    let sid = s.actor().session_id.unwrap();
    let patch = nomd_core::ItemPatch {
        priority: Some(1),
        ..nomd_core::ItemPatch::default()
    };
    assert!(s.update_item(2, patch).unwrap());
    // A claim of another item lists #2 by its title; the agent then
    // pulls it whole.
    pull(&mut s, 2, "MCP claim", "#2 Use SQLite for state");
    pull(&mut s, 2, "MCP show", "#2 Use SQLite for state");
    // Both in the second of the change: they read it (`seen_event`),
    // so they come after it, in the metrics too (#441).
    let c = s.connection();
    c.execute(
        "UPDATE injections SET title_only = (via = 'MCP claim'),
                                   at = (SELECT max(at) FROM events
                                          WHERE target_type = 'item' AND target_id = '2')
              WHERE via IN ('MCP claim', 'MCP show')",
        [],
    )
    .unwrap();

    let b = get(&s, &format!("/session/{sid}")).body;
    assert!(
        b.contains("Missed</dt><dd><a href=\"/item/2\">#2</a></dd>"),
        "{b}"
    );
    let rows = log_rows(&b, 2);
    assert_eq!(rows.len(), 3, "{rows:#?}");
    assert!(rows[0].contains("class=\"change\""), "{}", rows[0]);
    assert!(rows[0].contains(MISS), "the change: {}", rows[0]);
    assert!(rows[1].contains("title line only"), "{}", rows[1]);
    assert!(!rows[1].contains(MISS), "the title line: {}", rows[1]);
    assert!(rows[2].contains("<td>MCP show</td>"), "{}", rows[2]);
    assert!(!rows[2].contains(MISS), "the pull after: {}", rows[2]);
    assert_eq!(b.matches(MISS).count(), 1, "{b}");
}

/// The miss badge goes by the order the metrics go by (#441), not the
/// log's, which sorts by time first: a pull that read the event before
/// the change came before the change, although it was recorded in the
/// next second and the log shows it after. A pull recorded before
/// `seen_event` was kept, in the change's second, counts as before it
/// too, as in the metrics.
#[test]
fn miss_badge_goes_by_the_event_the_pull_read() {
    let mut s = store();
    let sid = s.actor().session_id.unwrap();
    pull(&mut s, 2, "MCP show", "#2 Use SQLite for state");
    let patch = nomd_core::ItemPatch {
        priority: Some(1),
        ..nomd_core::ItemPatch::default()
    };
    assert!(s.update_item(2, patch).unwrap());
    let check = |s: &Store| {
        let b = get(s, &format!("/session/{sid}")).body;
        assert!(
            b.contains("Missed</dt><dd><a href=\"/item/2\">#2</a></dd>"),
            "{b}"
        );
        let rows = log_rows(&b, 2);
        assert_eq!(rows.len(), 2, "{rows:#?}");
        assert!(rows[0].contains("class=\"change\""), "{}", rows[0]);
        assert!(!rows[0].contains(MISS), "the change: {}", rows[0]);
        assert!(rows[1].contains("<td>MCP show</td>"), "{}", rows[1]);
        assert!(rows[1].contains(MISS), "the pull: {}", rows[1]);
        assert_eq!(b.matches(MISS).count(), 1, "{b}");
    };
    let change_at = "(SELECT max(at) FROM events WHERE target_type = 'item' AND target_id = '2')";
    // The pull recorded in the second after the change.
    s.connection()
        .execute(
            &format!(
                "UPDATE injections SET at = strftime('%Y-%m-%dT%H:%M:%SZ', {change_at}, \
                 '+1 second') WHERE via = 'MCP show'"
            ),
            [],
        )
        .unwrap();
    check(&s);
    // Recorded before `seen_event` was kept, in the change's second.
    s.connection()
        .execute(
            &format!(
                "UPDATE injections SET seen_event = NULL, at = {change_at} \
                 WHERE via = 'MCP show'"
            ),
            [],
        )
        .unwrap();
    check(&s);
}

/// The session's log (#499): calls, context and changes in order,
/// filtered by kind, item and conversation, a page at a time.
#[test]
fn session_log_has_calls_changes_and_context_in_order() {
    use nomd_core::session_log::{CallVia, NewCall};
    let mut s = store();
    let sid = s.actor().session_id.unwrap();
    // The message hook, with the commit it saw.
    let mark = s.call_mark().unwrap();
    let mut hook = NewCall::new(CallVia::Hook, "UserPromptSubmit");
    hook.args = Some("look at #1");
    hook.commits = Some("abc1234 Parse the header");
    s.log_call(&mark, &hook).unwrap();
    // A show over MCP and what it gave.
    let mark = s.call_mark().unwrap();
    pull(&mut s, 1, "MCP show", "#1 Write the parser");
    let mut show = NewCall::new(CallVia::Mcp, "show");
    show.args = Some(r#"{"id":1}"#);
    show.answer = Some("#1 Write the parser");
    s.log_call(&mark, &show).unwrap();
    // A search by a subagent, which only read, and a command that
    // failed.
    s.set_agent(Some("agent-a".into()));
    let mark = s.call_mark().unwrap();
    let mut search = NewCall::new(CallVia::Mcp, "search");
    search.args = Some(r#"{"query":"parser","limit":2}"#);
    search.answer = Some("#1 Write the parser");
    s.log_call(&mark, &search).unwrap();
    s.set_agent(None);
    let mark = s.call_mark().unwrap();
    let mut cli = NewCall::new(CallVia::Cli, "status");
    cli.args = Some("status 2 nonsense");
    cli.error = Some("unknown status: nonsense");
    s.log_call(&mark, &cli).unwrap();
    // The agent starts #1; the session ends and nomd lets the claim go.
    let mark = s.call_mark().unwrap();
    let holder = s.actor().holder();
    s.start_item(1, &holder).unwrap();
    let mut start = NewCall::new(CallVia::Mcp, "start");
    start.args = Some(r#"{"id":1}"#);
    s.log_call(&mark, &start).unwrap();
    s.end_session(None).unwrap();

    let b = get(&s, &format!("/session/{sid}")).body;
    assert!(b.contains("<section id=\"log\">"), "{b}");
    // The message, once, with the commit the hook saw.
    assert_eq!(b.matches("look at #1").count(), 1, "{b}");
    assert!(b.contains("abc1234 Parse the header"));
    // Each call with its arguments, before what it gave and wrote.
    let call = b.find("<code>{&quot;id&quot;:1}</code>").expect(&b);
    let pulled = b.find("<pre class=\"sent\">#1 Write the parser").unwrap();
    assert!(call < pulled, "{b}");
    let search = b.find("MCP search").unwrap();
    assert!(pulled < search, "what the show gave, before the next call");
    assert!(b.contains("MCP search <span class=\"muted\">(subagent agent-a)</span>"));
    assert!(b.contains(
        "<code>nomd status 2 nonsense</code> <span class=\"badge oc-miss\">failed</span>"
    ));
    let started = b.find("MCP start").unwrap();
    let claimed = b.find("<code>claimed_by</code>").unwrap();
    assert!(started < claimed, "{b}");
    assert!(b.contains("released by nomd at the end"), "{b}");

    // Filters: kind, item, conversation.
    let calls = get(&s, &format!("/session/{sid}?show=calls")).body;
    assert!(calls.contains("MCP search") && !calls.contains("#1 Write the parser"));
    assert!(!calls.contains("<code>claimed_by</code>"));
    let about = get(&s, &format!("/session/{sid}?item=2")).body;
    assert!(about.contains("nomd status 2") && !about.contains("MCP search"));
    let sub = get(&s, &format!("/session/{sid}?who=agent-a")).body;
    assert!(sub.contains("MCP search") && !sub.contains("nomd status"));
    assert!(
        get(&s, &format!("/session/{sid}?item=99"))
            .body
            .contains("Nothing in this session matches the filter.")
    );

    // A page at a time.
    for _ in 0..LOG_PAGE {
        let mark = s.call_mark().unwrap();
        s.log_call(&mark, &NewCall::new(CallVia::Mcp, "todo"))
            .unwrap();
    }
    let first = get(&s, &format!("/session/{sid}")).body;
    assert!(first.contains("page 1 of 2"), "{first}");
    assert!(first.contains(&format!("<a href=\"/session/{sid}?page=2#log\">2</a>")));
    assert!(!first.contains("MCP todo <span") && first.contains("look at #1"));
    let second = get(&s, &format!("/session/{sid}?page=2")).body;
    assert!(second.contains("page 2 of 2") && !second.contains("look at #1"));
    let pt = get(&s, &format!("/pt/session/{sid}?page=2")).body;
    assert!(pt.contains("página 2 de 2"), "{pt}");
}

/// Every piece of text nomd records has a name of its own in the
/// session's history, in both languages (#406): the MCP tools' hints
/// included. One recorded by another version is just text.
#[test]
fn every_recorded_piece_has_its_own_label() {
    use nomd_core::context::{DEFAULT_COUNTER, HINT_DONE, Piece};
    for lang in [i18n::Lang::En, i18n::Lang::Pt] {
        i18n::set(lang, "/".into());
        let generic = t("text");
        let mut seen = BTreeSet::new();
        for &p in Piece::ALL {
            let label = piece_label(p.as_str());
            assert_ne!(label, generic, "{p}");
            assert!(seen.insert(label), "{p}: {label} names another piece too");
        }
        assert_eq!(piece_label("a piece of another version"), generic);
    }
    // The hints a show and a start bring, as the page shows them.
    let mut s = store();
    let sid = s.actor().session_id.unwrap();
    let start = "To work on it: start 1.";
    s.hint_once(Piece::HintStart, "MCP show", start, &DEFAULT_COUNTER)
        .unwrap();
    s.hint_once(Piece::HintDone, "MCP start", HINT_DONE, &DEFAULT_COUNTER)
        .unwrap();
    let b = get(&s, &format!("/session/{sid}")).body;
    for label in ["hint to start the work", "hint to close the work"] {
        assert!(
            b.contains(&format!("<span class=\"piece\">{label}</span>")),
            "{b}"
        );
    }
    assert!(!b.contains("<span class=\"piece\">text</span>"), "{b}");
    let pt = get(&s, &format!("/pt/session/{sid}")).body;
    for label in ["dica de começar o trabalho", "dica de fechar o trabalho"] {
        assert!(
            pt.contains(&format!("<span class=\"piece\">{label}</span>")),
            "{pt}"
        );
    }
}

/// A topic merge in the session's log shows the topic it went into, not
/// the event id it keeps as the value before (#756, #779).
#[test]
fn a_topic_merge_in_the_session_log_shows_no_event_id() {
    let mut s = store();
    topic(&mut s, "network", "Sockets, retries and timeouts.");
    s.merge_topic("network", "parser").unwrap();
    let sid = s.actor().session_id.unwrap();
    let b = get(&s, &format!("/session/{sid}")).body;
    let row = "topic network <span class=\"muted\">delete <code>merged_into</code></span> \
               <span class=\"body\">parser</span></td>";
    assert!(b.contains(row), "{b}");
}

/// The filter by item takes a call's number only where it is an item's: a
/// rule, a session, a Markdown file or a round of the same number is not it
/// (#846).
#[test]
fn the_item_filter_skips_numbers_of_other_things() {
    use nomd_core::session_log::{CallVia, NewCall};
    let mut s = store();
    let sid = s.actor().session_id.unwrap();
    let calls = [
        (CallVia::Mcp, "show", r#"{"id":12,"full":true}"#, true),
        (CallVia::Mcp, "start", r##"{"id":"#12"}"##, true),
        (CallVia::Mcp, "claim", r#"{"item_id":12}"#, true),
        (CallVia::Mcp, "show", r#"{"item":12}"#, true),
        (CallVia::Mcp, "update_item", r#"{"id":12}"#, true),
        (CallVia::Mcp, "set_status", r#"{"id":3,"notes":[12]}"#, true),
        (CallVia::Mcp, "set_status", r#"{"id":3,"note":12}"#, true),
        (
            CallVia::Mcp,
            "set_status",
            r#"{"id":3,"note_ids":[12]}"#,
            true,
        ),
        (CallVia::Mcp, "archive_item", r#"{"id":12}"#, true),
        (CallVia::Mcp, "link", r#"{"src":3,"dst":12}"#, true),
        (CallVia::Mcp, "create_item", r#"{"parent_id":12}"#, true),
        (CallVia::Mcp, "update_rule", r#"{"id":12}"#, false),
        (CallVia::Mcp, "set_rule_active", r#"{"id":12}"#, false),
        (CallVia::Mcp, "set_rule_triggers", r#"{"id":12}"#, false),
        (CallVia::Mcp, "update_rule", r#"{"item_id":12}"#, false),
        (CallVia::Mcp, "update_rule", r#"{"item":12}"#, false),
        (CallVia::Mcp, "set_rule_active", r#"{"item_id":12}"#, false),
        (CallVia::Mcp, "set_rule_active", r#"{"item":12}"#, false),
        (
            CallVia::Mcp,
            "set_rule_triggers",
            r#"{"item_id":12}"#,
            false,
        ),
        (CallVia::Mcp, "set_rule_triggers", r#"{"item":12}"#, false),
        (CallVia::Mcp, "close_handoff", r#"{"id":12}"#, false),
        (CallVia::Mcp, "md_read", r#"{"id":12}"#, false),
        (CallVia::Mcp, "md_classify", r#"{"id":12}"#, false),
        (CallVia::Mcp, "md_done", r#"{"id":12}"#, false),
        (CallVia::Cli, "show", "show 12", true),
        (CallVia::Cli, "link", "link 3 blocks 12", true),
        (CallVia::Cli, "rule edit", "rule edit 3 see #12", true),
        (CallVia::Cli, "rule edit", "rule edit 12 text", false),
        (CallVia::Cli, "md read", "md read 12", false),
        (CallVia::Cli, "round status", "round status 12", false),
        (CallVia::Cli, "todo", "todo 12", false),
        (CallVia::Cli, "handoff", "handoff --close 12", false),
    ];
    for (via, name, args, _) in calls {
        let mark = s.call_mark().unwrap();
        let mut call = NewCall::new(via, name);
        call.args = Some(args);
        s.log_call(&mark, &call).unwrap();
    }
    let log = s.session_log(sid).unwrap();
    let logged: Vec<&Entry> = log.iter().filter(|e| matches!(e, Entry::Call(_))).collect();
    assert_eq!(logged.len(), calls.len());
    for (e, (_, name, args, about)) in logged.into_iter().zip(calls) {
        assert_eq!(about_item(e, 12), about, "{name} {args}");
    }
    // On the page.
    let b = get(&s, &format!("/session/{sid}?item=12")).body;
    assert!(b.contains("MCP show") && b.contains("nomd link 3"), "{b}");
    assert!(!b.contains("MCP update_rule") && !b.contains("nomd md read"));
}

/// A name that holds an item in one tool holds none in the tools that do not
/// take it as such: every name, in every tool (#846). `md_done` takes a text
/// as `note`, which may be a number.
#[test]
fn a_tools_argument_is_an_item_only_where_the_tool_takes_one() {
    use nomd_core::session_log::{CallVia, NewCall};
    const OWN: [&str; 3] = ["id", "item", "item_id"];
    let names = [
        "id",
        "item",
        "item_id",
        "parent_id",
        "not_same_as",
        "notes",
        "note",
        "note_ids",
        "src",
        "dst",
        "session",
        "session_id",
        "limit",
        "part",
        "every",
        "priority",
        "seen_version",
    ];
    let takes = |tool: &str, name: &str| match tool {
        "show" | "start" | "claim" | "archive_item" => OWN.contains(&name),
        "update_item" => OWN.contains(&name) || name == "parent_id",
        "set_status" => OWN.contains(&name) || ["notes", "note", "note_ids"].contains(&name),
        "create_item" => ["parent_id", "not_same_as"].contains(&name),
        "create_plan" => name == "parent_id",
        "link" => ["src", "dst"].contains(&name),
        _ => false,
    };
    let tools = [
        "show",
        "start",
        "claim",
        "archive_item",
        "update_item",
        "set_status",
        "create_item",
        "create_plan",
        "link",
        "todo",
        "list_items",
        "search",
        "list_rules",
        "create_rule",
        "update_rule",
        "set_rule_active",
        "set_rule_triggers",
        "md_read",
        "md_classify",
        "md_done",
        "record_session",
        "close_handoff",
        "set_brief",
        "set_objective",
        "list_topics",
        "create_topic",
        "update_topic",
        "merge_topic",
    ];
    let mut s = store();
    let sid = s.actor().session_id.unwrap();
    let mut calls = Vec::new();
    for tool in tools {
        for name in names {
            for value in ["12", r#""12""#, r##"["#12"]"##] {
                calls.push((tool, name, format!("{{\"{name}\":{value}}}")));
            }
        }
    }
    for (tool, _, args) in &calls {
        let mark = s.call_mark().unwrap();
        let mut call = NewCall::new(CallVia::Mcp, tool);
        call.args = Some(args);
        s.log_call(&mark, &call).unwrap();
    }
    let log = s.session_log(sid).unwrap();
    let logged: Vec<&Entry> = log.iter().filter(|e| matches!(e, Entry::Call(_))).collect();
    assert_eq!(logged.len(), calls.len());
    for (e, (tool, name, args)) in logged.into_iter().zip(&calls) {
        assert_eq!(about_item(e, 12), takes(tool, name), "{tool} {args}");
    }
}

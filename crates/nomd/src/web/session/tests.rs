use super::*;
use nomd_core::Status;
use nomd_core::topics::{NewTopic, NoJudge};

use crate::web::i18n;
use crate::web::tests::{get, store};

#[test]
fn sessions_and_their_context_history() {
    use nomd_core::context::DEFAULT_COUNTER;
    let mut s = store();
    let sid = s.actor().session_id.unwrap();
    // Start gives the always rule; a message citing #1 gives the item,
    // the agent then changes it (hit) and pulls #2 before it was given
    // (miss).
    s.context_start(2500, &DEFAULT_COUNTER).unwrap();
    s.context_prompt("look at #1", &[], 2000, &DEFAULT_COUNTER)
        .unwrap();
    s.set_status(1, Status::InProgress, None).unwrap();
    s.record_pull(2, "MCP show", "").unwrap();
    s.connection()
        .execute(
            "UPDATE injections SET text = NULL WHERE origin = 'pulled'",
            [],
        )
        .unwrap();

    let list = get(&s, "/sessions");
    assert_eq!(list.status, 200);
    assert!(list.body.contains("class=\"active\">Sessions</a>"));
    assert!(
        list.body
            .contains(&format!("<a href=\"/session/{sid}\">{sid}</a>")),
        "{}",
        list.body
    );
    assert!(list.body.contains("by the agent"));
    // A limit of 0 is not given (#380): not "no sessions".
    let none = get(&s, "/sessions?limit=0").body;
    assert!(
        none.contains(&format!("<a href=\"/session/{sid}\">{sid}</a>")),
        "{none}"
    );

    let p = get(&s, &format!("/session/{sid}"));
    assert_eq!(p.status, 200);
    assert!(p.body.contains("Did the first part"), "the handoff");
    assert!(p.body.contains("<section id=\"log\">"));
    assert!(p.body.contains("rule R1"), "{}", p.body);
    // What: exactly the text that went in.
    // #1 is to do at P1: a title line at start, then in full for the
    // message (two lines of body, folded).
    assert!(
        p.body.contains(
            "<a href=\"/item/1\">#1</a> <span class=\"muted\">title line only</span>\
             <pre class=\"sent\">#1"
        ),
        "{}",
        p.body
    );
    assert!(p.body.contains("Write the &lt;parser&gt;</code></summary>"));
    assert!(p.body.contains("Second line</pre></details>"));
    assert!(p.body.contains("(text not recorded)"), "the empty pull");
    assert!(p.body.contains("cited"));
    assert!(p.body.contains("oc-hit"));
    assert!(p.body.contains("oc-miss"), "#2 pulled before given");
    // How: the message above what it brought, the tool that pulled,
    // and a muted guess where the source was not recorded.
    assert!(p.body.contains("Message: <q>look at #1</q>"), "{}", p.body);
    assert!(p.body.contains("<td>MCP show</td>"), "{}", p.body);
    assert!(
        p.body.contains("exact source\">SessionStart</span>"),
        "{}",
        p.body
    );
    assert!(p.body.contains("Missed</dt><dd><a href=\"/item/2\">#2</a>"));

    assert_eq!(get(&s, "/session/999").status, 404);
    // The handoff page links each session to its page.
    assert!(
        get(&s, "/handoff")
            .body
            .contains(&format!("<a href=\"/session/{sid}\">Session {sid}</a>"))
    );
}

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
    s.record_pull(2, "MCP show", "#2 Use SQLite for state")
        .unwrap();
    s.record_pull(1, "MCP show", "#1 Write the parser").unwrap();
    s.set_agent(None);
    s.record_pull(2, "MCP show", "#2 Use SQLite for state")
        .unwrap();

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
    s.record_pull(2, "MCP claim", "#2 Use SQLite for state")
        .unwrap();
    s.record_pull(2, "MCP show", "#2 Use SQLite for state")
        .unwrap();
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
    s.record_pull(2, "MCP show", "#2 Use SQLite for state")
        .unwrap();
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
    s.record_pull(1, "MCP show", "#1 Write the parser").unwrap();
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
    s.start_item(Some(1), &holder).unwrap();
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
    let (v, _) = s.list_topics().unwrap();
    s.create_topic(
        NewTopic {
            name: "network".into(),
            description: "Sockets, retries and timeouts.".into(),
            seen_version: Some(v),
            ..NewTopic::default()
        },
        &NoJudge,
    )
    .unwrap();
    s.merge_topic("network", "parser").unwrap();
    let sid = s.actor().session_id.unwrap();
    let b = get(&s, &format!("/session/{sid}")).body;
    let row = "topic network <span class=\"muted\">delete <code>merged_into</code></span> \
               <span class=\"body\">parser</span></td>";
    assert!(b.contains(row), "{b}");
}

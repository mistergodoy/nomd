use nomd_core::Status;

use crate::web::tests::{get, pull, store};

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
    pull(&mut s, 2, "MCP show", "");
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

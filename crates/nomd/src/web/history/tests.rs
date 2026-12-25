use super::*;
use nomd_core::{Actor, Choice, ItemPatch, Kind, NewItem, OwnerAnswer, Store};

use crate::web::tests::{get, legacy_ref, store};

/// The history of an item says what each link, file and topic event is
/// about (#498), as the item's links and references read it, from the
/// event's target: a link event has no value before and after (it read
/// ∅ → ∅); a file and a topic written here with none read the same.
#[test]
fn the_history_says_what_links_files_and_topics_are_about() {
    let mut s = store();
    let debt = s
        .create_item(NewItem::new(Kind::Debt, "Old reader"))
        .unwrap();
    s.link(2, LinkKind::Related, 1).unwrap();
    s.link(debt, LinkKind::Blocks, 1).unwrap();
    s.link(1, LinkKind::Supersedes, 3).unwrap();
    s.unlink(debt, LinkKind::Blocks, 1).unwrap();
    s.update_item(
        1,
        ItemPatch {
            add_refs: vec![
                (RefKind::File, "src/a.rs".into()),
                (RefKind::Url, "https://example.com/a:b".into()),
            ],
            ..ItemPatch::default()
        },
    )
    .unwrap();
    // A file and a topic with no value: read from the target too.
    let sid = s.actor().session_id.unwrap();
    s.connection()
        .execute(
            "INSERT INTO events(target_type, target_id, action, session_id)
                 VALUES ('ref', '1:file:src/old.rs', 'create', ?1),
                        ('tag', '1:old-topic', 'delete', ?1)",
            [sid],
        )
        .unwrap();
    let history = |s: &Store, target: &str| {
        let b = get(s, target).body;
        let start = b.find("<table class=\"events\">").unwrap();
        let end = start + b[start..].find("</table>").unwrap();
        b[start..end].to_owned()
    };
    let rows = |h: &str| -> Vec<String> { h.split("<tr").skip(2).map(str::to_owned).collect() };

    let h = history(&s, "/item/1");
    assert!(!h.contains('∅'), "{h}");
    let r = rows(&h);
    let row = |what: &str| {
        r.iter()
            .find(|row| row.contains(what))
            .unwrap_or_else(|| panic!("{what}: {h}"))
            .clone()
    };
    assert!(row("related to <a href=\"/item/2\">#2</a>").contains("link create"));
    let blocked = format!("blocked by <a href=\"/item/{debt}\">#{debt}</a>");
    assert_eq!(
        r.iter().filter(|row| row.contains(&blocked)).count(),
        2,
        "{h}"
    );
    assert!(row(&blocked).contains("link delete"), "newest first");
    assert!(row("supersedes <a href=\"/item/3\">#3</a>").contains("link create"));
    assert!(row("<span class=\"muted\">file</span> <code>src/a.rs</code>").contains("ref create"));
    // A web address keeps its colons, and is a link out.
    assert!(
        row(
            "<span class=\"muted\">url</span> <a href=\"https://example.com/a:b\" \
             rel=\"noreferrer noopener\">https://example.com/a:b</a>"
        )
        .contains("ref create")
    );
    assert!(row("<a class=\"tag\" href=\"/items?tag=parser\">parser</a>").contains("tag create"));
    assert!(
        row("<span class=\"muted\">file</span> <code>src/old.rs</code>").contains("ref create")
    );
    assert!(
        row("<a class=\"tag\" href=\"/items?tag=old-topic\">old-topic</a>").contains("tag delete")
    );

    // From the other end, the link reads the other way.
    let h = history(&s, "/item/3");
    assert!(
        h.contains("superseded by <a href=\"/item/1\">#1</a>"),
        "{h}"
    );
    let h = history(&s, &format!("/item/{debt}"));
    assert!(h.contains("blocks <a href=\"/item/1\">#1</a>"), "{h}");
    // In Portuguese.
    let h = history(&s, "/pt/item/2");
    assert!(
        h.contains("relacionado a <a href=\"/pt/item/1\">#1</a>"),
        "{h}"
    );

    // The session's log says it too, with no value before and after.
    let b = get(&s, &format!("/session/{sid}")).body;
    for (what, object) in [
        (
            "ref create",
            "<span class=\"muted\">file</span> <code>src/a.rs</code>",
        ),
        (
            "ref create",
            "<span class=\"muted\">file</span> <code>src/old.rs</code>",
        ),
        (
            "tag delete",
            "<a class=\"tag\" href=\"/items?tag=old-topic\">old-topic</a>",
        ),
    ] {
        let (kind, action) = what.split_once(' ').unwrap();
        let row = format!(
            "<a href=\"/item/1\">#1</a> {kind} <span class=\"muted\">{action}</span> {object}</td>"
        );
        assert!(b.contains(&row), "{row}: {b}");
    }
    assert!(
        b.contains(
            "link <a href=\"/item/2\">#2</a> related <a href=\"/item/1\">#1</a> \
             <span class=\"muted\">create</span> </td>"
        ),
        "{b}"
    );
}

/// What the history reads from an event's target is escaped and
/// masked (#498): a reference from before they were refused (#325) keeps
/// a secret in its target, and the history keeps it after the reference
/// is removed; masked, there or on the page, it is text, not a link. Only
/// an http(s) address is a link out, never `javascript:`. The session's
/// log reads it the same, also a target the history cannot read. A
/// reference still on the item is masked too, in its list and in the
/// edit form, and so is a value that starts with the name of its
/// secret (`password=…`), which the number and kind before it in the
/// target would hide from the detector, and each secret of an address
/// with two.
#[test]
fn the_history_escapes_and_masks_what_it_reads_from_the_target() {
    const GH: &str = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
    const PIN: &str = "password=73519";
    const TWO: &str = "https://example.com/two?password=zq7391x&token=wv4826y";
    let mut s = store();
    let secret_url = format!("https://example.com/hook?access={GH}");
    legacy_ref(&s, RefKind::Url, &secret_url);
    legacy_ref(
        &s,
        RefKind::Url,
        &format!("https://example.com/kept?access={GH}"),
    );
    legacy_ref(&s, RefKind::File, PIN);
    legacy_ref(&s, RefKind::Url, TWO);
    let refs = vec![
        (RefKind::Url, "javascript:alert(1)".to_owned()),
        (RefKind::Url, "https://example.com/\"><b>x".to_owned()),
        (RefKind::File, "src/<i>a</i>.rs".to_owned()),
    ];
    s.update_item(
        1,
        ItemPatch {
            add_refs: refs,
            ..ItemPatch::default()
        },
    )
    .unwrap();
    s.update_item(
        1,
        ItemPatch {
            remove_refs: vec![(RefKind::Url, secret_url)],
            ..ItemPatch::default()
        },
    )
    .unwrap();
    // A topic from before topics with markup, one with a secret, and a
    // reference of a kind nomd no longer reads, written by hand.
    let sid = s.actor().session_id.unwrap();
    s.connection()
        .execute(
            &format!(
                "INSERT INTO events(target_type, target_id, action, session_id)
                     VALUES ('tag', '1:<b>t</b>&x', 'create', ?1),
                            ('tag', '1:{GH}', 'delete', ?1),
                            ('ref', '1:gone:{GH}', 'create', ?1),
                            ('ref', '1:gone:{PIN}', 'create', ?1)"
            ),
            [sid],
        )
        .unwrap();

    let page = get(&s, "/item/1").body;
    assert!(!page.contains("ghp_"), "{page}");
    assert!(!page.contains(PIN), "{page}");
    let masked = "<code>https://example.com/hook?access=[secret: ";
    assert_eq!(page.matches(masked).count(), 2, "added and removed: {page}");
    assert!(!page.contains("href=\"https://example.com/hook"), "{page}");
    // Still on the item: masked in its references and in the history.
    let kept = "<code>https://example.com/kept?access=[secret: ";
    assert_eq!(page.matches(kept).count(), 2, "listed and added: {page}");
    assert!(!page.contains("href=\"https://example.com/kept"), "{page}");
    assert_eq!(
        page.matches("<code>password=[secret: ").count(),
        2,
        "listed and added: {page}"
    );
    assert!(
        page.contains("<textarea name=\"files\" rows=\"2\">\npassword=[secret: "),
        "the edit form: {page}"
    );
    // Both secrets of the address with two, not only the first.
    assert!(
        !page.contains("zq7391x") && !page.contains("wv4826y"),
        "{page}"
    );
    let two = "<code>https://example.com/two?password=[secret: a password or token \
               assigned to a name]&amp;token=[secret: ";
    assert_eq!(page.matches(two).count(), 2, "listed and added: {page}");
    assert!(page.contains("<code>[secret: "), "the topic: {page}");
    // javascript: is not a link, here or in the references.
    assert!(!page.contains("href=\"javascript:"), "{page}");
    assert!(
        page.contains("<span class=\"muted\">url</span> <code>javascript:alert(1)</code>"),
        "{page}"
    );
    // Markup is text, in the address, its link and the file.
    assert!(
        !page.contains("<b>x") && !page.contains("<i>a</i>"),
        "{page}"
    );
    assert!(
        page.contains(
            "<a href=\"https://example.com/&quot;&gt;&lt;b&gt;x\" rel=\"noreferrer noopener\">"
        ),
        "{page}"
    );
    assert!(
        page.contains("<code>src/&lt;i&gt;a&lt;/i&gt;.rs</code>"),
        "{page}"
    );
    assert!(
        page.contains(
            "<a class=\"tag\" href=\"/items?tag=%3Cb%3Et%3C%2Fb%3E%26x\">\
             &lt;b&gt;t&lt;/b&gt;&amp;x</a>"
        ),
        "{page}"
    );
    assert!(!page.contains("<b>t</b>"), "{page}");

    // The session's log: masked and escaped too, the reference it
    // cannot read included.
    let log = get(&s, &format!("/session/{sid}")).body;
    assert!(!log.contains("ghp_"), "{log}");
    assert!(!log.contains(PIN), "{log}");
    assert!(
        !log.contains("zq7391x") && !log.contains("wv4826y"),
        "{log}"
    );
    assert_eq!(log.matches(two).count(), 1, "added: {log}");
    assert_eq!(log.matches(masked).count(), 2, "{log}");
    assert!(log.contains("ref 1:gone:[secret: "), "{log}");
    assert!(log.contains("ref 1:gone:password=[secret: "), "{log}");
    assert!(!log.contains("href=\"javascript:"), "{log}");
    assert!(
        !log.contains("<b>t</b>") && !log.contains("<i>a</i>"),
        "{log}"
    );
}

/// #593: the history of an item's page marks an approval and an answer
/// given by a `nomd` with no session, and not those of the web page or
/// of a session's conversation.
#[test]
fn the_history_marks_what_came_from_a_terminal_with_no_session() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let ask = [Choice::new("SQLite", None), Choice::new("Postgres", None)];
    let kept = nomd_core::Kept::Nothing("a test".into());
    for id in 1..=2 {
        s.create_item(NewItem::new(Kind::Task, format!("Task {id}")))
            .unwrap();
        s.start_item(Some(id), "cli").unwrap();
        s.ask_owner(id, "Which?", &ask).unwrap();
        let via = if id == 1 {
            nomd_core::Event::AT_TERMINAL
        } else {
            "chat"
        };
        s.answer_owner(id, &OwnerAnswer::Choice(0, None), via, true)
            .unwrap();
        s.submit_review(id, Some("written"), Some(&kept)).unwrap();
        if id == 2 {
            s.set_on_web();
        }
        s.finish_item(id, Some("read it"), None).unwrap();
    }
    let page = get(&s, "/item/1").body;
    assert!(
        page.contains("(approved at the terminal, no session)"),
        "{page}"
    );
    assert!(
        page.contains("(answered at the terminal, no session)"),
        "{page}"
    );
    let page = get(&s, "/pt/item/1").body;
    assert!(
        page.contains("(aprovado pelo terminal, sem sessão)"),
        "{page}"
    );
    assert!(
        page.contains("(respondido pelo terminal, sem sessão)"),
        "{page}"
    );
    let page = get(&s, "/item/2").body;
    assert!(
        page.contains("Reviewed by the owner (web): read it"),
        "{page}"
    );
    assert!(!page.contains("at the terminal, no session"), "{page}");
}

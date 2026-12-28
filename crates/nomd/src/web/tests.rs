use super::*;
use nomd_core::topics::{NewTopic, NoJudge};
use nomd_core::{
    Actor, Choice, Kept, Kind, LinkKind, NewItem, RefKind, RuleTrigger, Status, secrets,
};

use super::http::Headers;
use super::post::post;
use super::query::encode;

pub(super) fn store() -> Store {
    let mut s = Store::open_in_memory(Actor {
        branch: Some("main".into()),
        ..Actor::default()
    })
    .unwrap();
    s.set_base_branch("main").unwrap();
    let (v, _) = s.list_topics().unwrap();
    s.create_topic(
        NewTopic {
            name: "parser".into(),
            description: "Reading source files into a tree.".into(),
            aliases: vec!["parsing".into()],
            seen_version: Some(v),
            ..NewTopic::default()
        },
        &NoJudge,
    )
    .unwrap();
    let mut a = NewItem::new(Kind::Task, "Write the <parser>");
    a.priority = 1;
    a.body = Some("Needs #2 first.\nSecond line".into());
    a.tags = vec!["parser".into()];
    s.create_item(a).unwrap();
    s.create_item(NewItem::new(Kind::Decision, "Use SQLite for state"))
        .unwrap();
    let mut n = NewItem::new(Kind::Note, "Old note about parsing");
    n.priority = 3;
    let n = s.create_item(n).unwrap();
    s.set_status(n, Status::Discarded, None).unwrap();
    s.create_rule("project", "Answer in Portuguese", true)
        .unwrap();
    s.create_rule("src/**", "Every parser change needs a test", false)
        .unwrap();
    s.start_session(Some("ext-1")).unwrap();
    s.record_session("Did the first part", "Write the rest")
        .unwrap();
    s
}

/// Creates topic `name`, the list read just before, with no judge.
pub(super) fn topic(s: &mut Store, name: &str, description: &str) {
    let new = NewTopic {
        name: name.into(),
        description: description.into(),
        seen_version: Some(s.list_topics().unwrap().0),
        ..NewTopic::default()
    };
    s.create_topic(new, &NoJudge).unwrap();
}

/// The conversation reads item `id` itself through `via` (`MCP show`), and
/// gets `text`.
pub(super) fn pull(s: &mut Store, id: i64, via: &str, text: &str) {
    let mark = s.event_mark().unwrap();
    s.record_pull(id, via, text, mark).unwrap();
}

pub(super) fn get(s: &Store, target: &str) -> Page {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    route(s, path, &Params::parse(query))
}

/// Every page in Portuguese (#94): no text of the page left without
/// a translation, links kept under /pt/, the way back to English.
#[test]
fn every_page_in_portuguese() {
    let mut s = store();
    // A bit of everything the pages show.
    let blocked = s
        .create_item(NewItem::new(Kind::Bug, "Waits for the vendor"))
        .unwrap();
    s.set_status(blocked, Status::Blocked, Some("the vendor"))
        .unwrap();
    // In progress, held by another session.
    s.set_status(1, Status::InProgress, None).unwrap();
    s.release(1, None).unwrap();
    s.claim(1, "session-9").unwrap();
    s.link(2, LinkKind::Related, 1).unwrap();
    s.link(blocked, LinkKind::Blocks, 1).unwrap();
    s.create_rule("project", "Inactive one", false).unwrap();
    s.set_rule_active(3, false).unwrap();
    s.create_rule_with(
        "project",
        "Tag only from main",
        false,
        &[
            RuleTrigger::Words("release".into()),
            RuleTrigger::Command("git tag*".into()),
        ],
    )
    .unwrap();
    s.start_session(Some("ext-2")).unwrap();
    s.set_context_via("SessionStart startup");
    s.context_start(2500, &nomd_core::context::DEFAULT_COUNTER)
        .unwrap();
    s.context_prompt(
        "fix #1 and the parser",
        &[],
        2000,
        &nomd_core::context::DEFAULT_COUNTER,
    )
    .unwrap();
    pull(&mut s, 2, "MCP show", "#2 decision");
    s.take_compaction("ext-2", "compaction-1").unwrap();
    s.context_start(2500, &nomd_core::context::DEFAULT_COUNTER)
        .unwrap();
    let sid = s.actor().session_id.unwrap();
    // In review, returned from it, and waiting on the owner (#591).
    let holder = s.actor().holder();
    let mut submitted = Vec::new();
    for title in ["Reviewed one", "Returned one"] {
        let id = s.create_item(NewItem::new(Kind::Task, title)).unwrap();
        s.start_item(id, &holder).unwrap();
        s.submit_review(id, Some("Written"), Some(&Kept::Nothing("x".into())))
            .unwrap();
        submitted.push(id);
    }
    s.set_status(submitted[1], Status::Open, Some("no test"))
        .unwrap();
    let asked = s.create_item(NewItem::new(Kind::Task, "Pick one")).unwrap();
    s.start_item(asked, &holder).unwrap();
    s.ask_owner(
        asked,
        "Which?",
        &[
            Choice::new("This", Some("why".into())),
            Choice::new("That", None),
        ],
    )
    .unwrap();
    // A review round (#431): a batch held, verdicts of each sort.
    let round = s.open_round(1, None, "orchestrator").unwrap();
    let found = |title: &str| nomd_core::rounds::NewCandidate {
        title: title.into(),
        lead: title.starts_with("Look"),
        unit: Some("src/parser.rs".into()),
        ..Default::default()
    };
    let ids = s
        .add_candidates(
            round,
            &[
                found("Off by one"),
                found("Look at the lexer"),
                found("Same off by one"),
            ],
            "finder",
        )
        .unwrap();
    s.make_batches(round, 2, true).unwrap();
    s.next_batch(round, "checker", None).unwrap();
    let mut v =
        nomd_core::rounds::VerdictGiven::new(nomd_core::rounds::Verdict::Confirmed, "checker");
    v.note = Some("Reproduced, see #2".into());
    s.give_verdict(ids[0], &v).unwrap();
    let mut v =
        nomd_core::rounds::VerdictGiven::new(nomd_core::rounds::Verdict::Duplicate, "checker");
    v.duplicate_of = Some(ids[0]);
    s.give_verdict(ids[2], &v).unwrap();
    let c = s.candidate(ids[0]).unwrap();
    let item = s.promotion_item(&c).unwrap();
    s.promote_candidate(&c, item, |_| Ok(None)).unwrap();
    let owner_pages = [
        format!("/pt/round/{round}"),
        format!("/pt/item/{}", submitted[0]),
        format!("/pt/item/{}", submitted[1]),
        format!("/pt/item/{asked}"),
        format!("/pt/owner?answered={asked}"),
    ];
    for target in [
        "/pt",
        "/pt/owner",
        "/pt/rules?all=1&done=edit&rule=1",
        "/pt/rules?done=same&rule=1",
        "/pt/workflows?done=saved&name=queue",
        "/pt/workflows?done=same&name=queue",
        "/pt/workflows?done=back&name=queue",
        "/pt/workflows?done=removed&name=x",
        "/pt/handoff",
        "/pt/todo",
        "/pt/items?closed=1&archived=1",
        "/pt/items?kind=task",
        "/pt/items?status=review",
        "/pt/items?kind=bug",
        "/pt/items?kind=debt",
        "/pt/items?kind=decision",
        "/pt/items?kind=note",
        "/pt/items?q=parser",
        "/pt/topics",
        "/pt/rounds",
        "/pt/sessions",
        "/pt/session/1",
        &format!("/pt/session/{sid}"),
        "/pt/item/1",
        "/pt/item/3",
        "/pt/docs?open=1",
        "/pt/nowhere",
        "/pt/item/999",
    ]
    .into_iter()
    .chain(owner_pages.iter().map(String::as_str))
    {
        let p = get(&s, target);
        assert!(p.body.contains("<html lang=\"pt-BR\">"), "{target}");
        // Only the language link leaves /pt/.
        assert_eq!(
            p.body.matches("href=\"/").count(),
            p.body.matches("href=\"/pt/").count() + 1,
            "{target}: a link out of /pt/"
        );
    }
    assert_eq!(i18n::missing(), Vec::<String>::new());

    let p = get(&s, "/pt/items?kind=task&closed=1");
    assert!(p.body.contains("<a href=\"/pt/\">Início</a>"));
    assert!(p.body.contains("action=\"/pt/items\""));
    assert!(p.body.contains(
        "<a class=\"lang\" href=\"/items?kind=task&amp;closed=1\" hreflang=\"en\" \
         lang=\"en\">English</a>"
    ));
    // English is untouched, and links to the same page in Portuguese.
    let p = get(&s, "/rules");
    assert!(p.body.contains("<html lang=\"en\">") && p.body.contains(">Rules</a>"));
    assert!(
        p.body
            .contains("<a class=\"lang\" href=\"/pt/rules\" hreflang=\"pt-BR\"")
    );
    assert!(get(&s, "/pt/").body.contains("<html lang=\"pt-BR\">"));
    assert_eq!(get(&s, "/ptx").status, 404);
}

/// The language link stays on this server whatever the path (#400):
/// one the browser would read as another host (`//host`, `\host`, or
/// with a tab or a line break, which it drops) goes to a path of this
/// one, the query kept; `%2F` comes to the route already decoded.
#[test]
fn the_language_link_stays_on_this_server() {
    let s = store();
    let lang_href = |p: &Page| {
        p.body
            .split("<a class=\"lang\" href=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap()
            .to_owned()
    };
    for (path, href) in [
        ("/pt//evil.example/x", "/evil.example/x"),
        ("/pt///evil.example/x", "/evil.example/x"),
        ("/pt/\\evil.example/x", "/%5Cevil.example/x"),
        ("/pt/\t/evil.example/x", "/%09/evil.example/x"),
        ("/pt/\n/evil.example/x", "/%0A/evil.example/x"),
        ("//evil.example/x", "/pt/evil.example/x"),
    ] {
        let p = route(&s, path, &Params::parse("a=1"));
        assert_eq!(p.status, 404, "{path:?}");
        assert_eq!(lang_href(&p), format!("{href}?a=1"), "{path:?}");
    }
    let (p, _) = answer(
        "GET /pt/%2F%2Fevil.example/x HTTP/1.1",
        Some("127.0.0.1:7700"),
        7700,
        || Ok(&s),
    );
    assert_eq!(p.status, 404);
    assert_eq!(lang_href(&p), "/evil.example/x");
    // The page's own paths keep their link.
    assert_eq!(lang_href(&get(&s, "/pt/item/1")), "/item/1");
    assert_eq!(lang_href(&get(&s, "/pt")), "/");
    assert_eq!(lang_href(&get(&s, "/item/1")), "/pt/item/1");
    assert_eq!(lang_href(&get(&s, "/pt/sessões")), "/sess%C3%B5es");
}

/// Table rows of an item list, by item id.
pub(super) fn ids(page: &Page) -> Vec<i64> {
    page.body
        .split("<td class=\"num\"><a href=\"/item/")
        .skip(1)
        .map(|p| p.split('"').next().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn files_route_serves_only_attached_images() {
    // In memory there is no files/ directory: every name is 404.
    let s = store();
    assert_eq!(get(&s, "/files/../state.db").status, 404);
    assert_eq!(get(&s, "/files/00ff00ff00ff00ff-x.png").status, 404);
}

/// The headers of the page's own form, as a browser sends them.
pub(super) fn form_headers() -> Headers {
    Headers {
        host: Some("127.0.0.1:7700".into()),
        origin: Some("null".into()),
        fetch_site: Some("same-origin".into()),
        content_type: Some("application/x-www-form-urlencoded".into()),
        content_length: None,
    }
}

/// What the page answers to `body`, a form sent to `target` as a browser sends
/// it from the page: `read` is the store of the pages, and the write goes
/// through one of its own on the same file.
pub(super) fn send(read: &Store, target: &str, body: &str) -> Page {
    send_with(&form_headers(), read, target, body)
}

/// [`send`], with the headers `h`.
pub(super) fn send_with(h: &Headers, read: &Store, target: &str, body: &str) -> Page {
    let path = Path::new(read.connection().path().unwrap());
    post(
        &format!("POST {target} HTTP/1.1"),
        h,
        body,
        7700,
        || Ok(read),
        || Store::open(path, Actor::default()),
    )
}

/// The value of attribute `name` in `tag`, unescaped.
fn attr(tag: &str, name: &str) -> Option<String> {
    let key = format!(" {name}=\"");
    let at = tag.find(&key)? + key.len();
    let end = tag[at..].find('"')? + at;
    Some(unescape(&tag[at..end]))
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// What a browser sends for the form of `page` that does `what`
/// (#667), the `n`th of them: its inputs (boxes and radios only when
/// checked), the selected option of each select and its textareas
/// (line breaks as CRLF), with `set` in place of what the page put
/// in the fields it names (a field named more than once takes every
/// value, as boxes of one name do).
pub(super) fn browser_form(page: &str, what: &str, n: usize, set: &[(&str, &str)]) -> String {
    let marker = format!("<input type=\"hidden\" name=\"do\" value=\"{what}\">");
    let start = page.match_indices(&marker).nth(n).expect(what).0;
    let form = &page[start..start + page[start..].find("</form>").unwrap()];
    let mut fields: Vec<(String, String)> = vec![("do".into(), what.into())];
    let token_at = page[..start].rfind("name=\"token\" value=\"").unwrap();
    fields.push((
        "token".into(),
        attr(&page[token_at - 1..start], "value").unwrap(),
    ));
    let mut rest = form;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        let end = rest.find('>').unwrap();
        let tag = &rest[..=end];
        if tag.starts_with("<input ") && !tag.contains("name=\"do\"") {
            let checkable = tag.contains("type=\"checkbox\"") || tag.contains("type=\"radio\"");
            if let Some(name) = attr(tag, "name")
                && (!checkable || tag.contains(" checked"))
            {
                fields.push((name, attr(tag, "value").unwrap_or_default()));
            }
        } else if tag.starts_with("<textarea ") {
            let close = rest.find("</textarea>").unwrap();
            let text = rest[end + 1..close]
                .strip_prefix('\n')
                .unwrap_or(&rest[end + 1..close]);
            fields.push((
                attr(tag, "name").unwrap(),
                unescape(text).replace('\n', "\r\n"),
            ));
        } else if tag.starts_with("<select ") {
            let close = rest.find("</select>").unwrap();
            let options = &rest[end + 1..close];
            let chosen = options
                .split("<option ")
                .skip(1)
                .find(|o| o.contains(" selected"))
                .or_else(|| options.split("<option ").nth(1))
                .unwrap();
            fields.push((
                attr(tag, "name").unwrap(),
                attr(&format!(" {chosen}"), "value").unwrap(),
            ));
        }
        rest = &rest[end + 1..];
    }
    for (k, _) in set {
        fields.retain(|(f, _)| f != k);
    }
    for (k, v) in set {
        fields.push(((*k).to_owned(), (*v).to_owned()));
    }
    fields
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// A reference of item 1 with a secret, and its event, as nomd wrote
/// them before refusing it (#325).
pub(super) fn legacy_ref(s: &Store, kind: RefKind, value: &str) {
    let sql = format!(
        "INSERT INTO refs(item_id, kind, value) VALUES (1, '{kind}', '{value}');
             INSERT INTO events(target_type, target_id, action, new_value, session_id)
               VALUES ('ref', '1:{kind}:{value}', 'create', '{}', {});",
        secrets::mask(value),
        s.actor()
            .session_id
            .map_or_else(|| "NULL".to_owned(), |id| id.to_string()),
    );
    s.connection().execute_batch(&sql).unwrap();
}

/// A database for the forms of an item's page (#667): `items` tasks
/// and the topics parser and search.
pub(super) fn form_db(items: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut w = Store::open(&path, Actor::default()).unwrap();
    for (name, description) in [
        ("parser", "Reading source files into a tree."),
        ("search", "Finding items by words, ranked by relevance."),
    ] {
        topic(&mut w, name, description);
    }
    for title in items {
        w.create_item(NewItem::new(Kind::Task, *title)).unwrap();
    }
    (dir, path)
}

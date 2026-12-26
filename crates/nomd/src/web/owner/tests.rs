use super::*;
use nomd_core::{Actor, Kind, LinkKind, NewItem};

use crate::web::form::form_token;
use crate::web::http::Headers;
use crate::web::post::post;
use crate::web::route;

/// The owner's answer from the form of `/owner` (#591), written through the
/// store; a form from another site, host or process, or to a path that
/// takes none, is refused.
#[test]
fn the_owners_answer_is_written_only_from_the_pages_own_form() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut w = Store::open(&path, Actor::default()).unwrap();
    for title in ["Pick a storage", "Pick a name", "Build on it"] {
        w.create_item(NewItem::new(Kind::Task, title)).unwrap();
    }
    w.link(1, LinkKind::Blocks, 3).unwrap();
    let choices = [
        Choice::new("SQLite", Some("one file".into())),
        Choice::new("Postgres <server>", None),
    ];
    for (id, q) in [(1, "Which storage?"), (2, "Which name?")] {
        w.start_item(id, "cli").unwrap();
        w.ask_owner(id, q, &choices).unwrap();
    }
    drop(w);
    let read = Store::open_read_only(&path).unwrap();

    let page = route(&read, "/owner", &Params::default());
    assert_eq!(page.status, 200);
    let b = &page.body;
    assert!(
        b.contains("Which storage?") && b.contains("Which name?"),
        "{b}"
    );
    assert!(b.contains("<b>b) Postgres &lt;server&gt;</b>"), "{b}");
    assert!(
        b.contains(&format!("name=\"token\" value=\"{}\"", form_token())),
        "{b}"
    );
    assert!(
        b.contains("Waiting on you <span class=\"count\">2</span>"),
        "{b}"
    );
    let todo = route(&read, "/todo", &Params::default()).body;
    assert!(
        todo.contains("<h2 id=\"owner\">Waiting on you</h2>"),
        "{todo}"
    );
    assert!(todo.contains("asks the owner: Which storage?"), "{todo}");

    let headers = |origin: Option<&str>| Headers {
        host: Some("127.0.0.1:7700".into()),
        origin: origin.map(str::to_owned),
        fetch_site: Some("same-origin".into()),
        content_type: Some("application/x-www-form-urlencoded".into()),
        content_length: None,
    };
    let ok = headers(Some("http://127.0.0.1:7700"));
    let form = |rest: &str| format!("token={}&{rest}", form_token());
    let send = |line: &str, h: &Headers, body: &str| {
        post(
            line,
            h,
            body,
            7700,
            || Ok(&read),
            || Store::open(&path, Actor::default()),
        )
    };
    // Refused, and nothing written.
    let p = send(
        "POST /owner HTTP/1.1",
        &headers(Some("http://evil.example")),
        &form("id=1&choice=a"),
    );
    assert_eq!(p.status, 403, "{}", p.body);
    // `Origin: null` (pages go out with no-referrer): only with the
    // browser saying the form is this site's.
    let mut null = headers(Some("null"));
    null.fetch_site = None;
    assert_eq!(
        send("POST /owner HTTP/1.1", &null, &form("id=1&choice=a")).status,
        403
    );
    let mut cross = headers(Some("null"));
    cross.fetch_site = Some("cross-site".into());
    assert_eq!(
        send("POST /owner HTTP/1.1", &cross, &form("id=1&choice=a")).status,
        403
    );
    let mut cross = headers(None);
    cross.fetch_site = Some("cross-site".into());
    assert_eq!(
        send("POST /owner HTTP/1.1", &cross, &form("id=1&choice=a")).status,
        403
    );
    let mut other_host = headers(None);
    other_host.host = Some("evil.example:7700".into());
    assert_eq!(
        send("POST /owner HTTP/1.1", &other_host, &form("id=1&choice=a")).status,
        403
    );
    let p = send("POST /owner HTTP/1.1", &ok, "token=old&id=1&choice=a");
    assert_eq!(p.status, 403);
    assert!(p.body.contains("reload the page"), "{}", p.body);
    let mut json = headers(None);
    json.content_type = Some("application/json".into());
    assert_eq!(
        send("POST /owner HTTP/1.1", &json, &form("id=1&choice=a")).status,
        400
    );
    assert_eq!(
        send("POST /items HTTP/1.1", &ok, &form("id=1&choice=a")).status,
        405
    );
    let p = send("POST /owner HTTP/1.1", &ok, &form("id=1"));
    assert_eq!(p.status, 400);
    assert!(p.body.contains("pick an alternative"), "{}", p.body);
    let p = send("POST /owner HTTP/1.1", &ok, &form("id=1&choice=z"));
    assert_eq!(p.status, 400);
    assert_eq!(read.get_item(1).unwrap().status, Status::AwaitingOwner);

    // An alternative, with what the owner adds; from the page as a
    // browser sends it (`Origin: null`, same-origin).
    let p = send(
        "POST /owner HTTP/1.1",
        &headers(Some("null")),
        &form("id=1&choice=b&text=a+small+one"),
    );
    assert_eq!(p.status, 303, "{}", p.body);
    assert_eq!(p.location.as_deref(), Some("/owner?answered=1#i1"));
    let i = read.get_item(1).unwrap();
    assert_eq!(i.status, Status::Open);
    let body = i.body.unwrap();
    assert!(
        body.contains("web) to: Which storage?\nb) Postgres <server>\na small one"),
        "{body}"
    );
    let after = route(&read, "/owner", &Params::parse("answered=1")).body;
    assert!(
        after.contains("Answer recorded: <a href=\"/item/1\">#1</a>"),
        "{after}"
    );
    assert!(!after.contains("Which storage?"), "{after}");
    // Again: no longer waits, refused on the page, with why.
    let p = send("POST /owner HTTP/1.1", &ok, &form("id=1&choice=a"));
    assert_eq!(p.status, 400);
    assert!(
        p.body.contains("The answer was not recorded:"),
        "{}",
        p.body
    );

    // Something else, from the page in Portuguese, without Origin.
    let p = send(
        "POST /pt/owner HTTP/1.1",
        &headers(None),
        &form("id=2&choice=other&text=neither"),
    );
    assert_eq!(p.status, 303, "{}", p.body);
    assert_eq!(p.location.as_deref(), Some("/pt/owner?answered=2#i2"));
    let body = read.get_item(2).unwrap().body.unwrap();
    assert!(body.contains("Instead: neither"), "{body}");
    let events: i64 = read
        .connection()
        .query_row(
            "SELECT count(*) FROM events WHERE target_id = '2' AND session_id IS NULL
                   AND field = 'status' AND new_value = 'open'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(events, 1);
}

/// An alternative that only defers the item (#595) is marked on the
/// form; picked, the item waits blocked, out of the to-do list, and the
/// page says so.
#[test]
fn an_alternative_that_waits_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut w = Store::open(&path, Actor::default()).unwrap();
    w.create_item(NewItem::new(Kind::Task, "Publish")).unwrap();
    w.start_item(1, "cli").unwrap();
    w.ask_owner(
        1,
        "Publish now?",
        &[
            Choice::new("publish", Some("today".into())),
            Choice::new("wait", Some("not for now".into())).waiting(),
        ],
    )
    .unwrap();
    drop(w);
    let read = Store::open_read_only(&path).unwrap();
    let b = route(&read, "/owner", &Params::default()).body;
    assert!(
        b.contains(
            "<b>b) wait</b> not for now <span class=\"badge\">keeps it waiting, out of the \
             to-do list</span>"
        ),
        "{b}"
    );
    let b = route(&read, "/pt/owner", &Params::default()).body;
    assert!(b.contains("deixa esperando, fora da lista"), "{b}");
    let h = Headers {
        host: Some("127.0.0.1:7700".into()),
        origin: Some("http://127.0.0.1:7700".into()),
        fetch_site: Some("same-origin".into()),
        content_type: Some("application/x-www-form-urlencoded".into()),
        content_length: None,
    };
    let p = post(
        "POST /owner HTTP/1.1",
        &h,
        &format!("token={}&id=1&choice=b", form_token()),
        7700,
        || Ok(&read),
        || Store::open(&path, Actor::default()),
    );
    assert_eq!(p.status, 303, "{}", p.body);
    assert_eq!(read.get_item(1).unwrap().status, Status::Blocked);
    let after = route(&read, "/owner", &Params::parse("answered=1")).body;
    assert!(
        after.contains("Answer recorded: <a href=\"/item/1\">#1</a> waits, out of the to-do list"),
        "{after}"
    );
}

/// What the owner told to wait (#664) stays on `/owner`, with a form
/// to release it, and the lists of what waits outside point there;
/// released, it goes back to the to-do list, the release in its body,
/// and leaves the page. An item blocked by something outside is not
/// there, and a release of it is refused.
#[test]
fn what_the_owner_told_to_wait_is_released_on_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut w = Store::open(&path, Actor::default()).unwrap();
    w.create_item(NewItem::new(Kind::Task, "Publish")).unwrap();
    w.create_item(NewItem::new(Kind::Task, "Sign <it>"))
        .unwrap();
    w.set_status(2, Status::Blocked, Some("the lawyer"))
        .unwrap();
    w.start_item(1, "cli").unwrap();
    w.ask_owner(
        1,
        "Publish now?",
        &[
            Choice::new("publish", Some("today".into())),
            Choice::new("wait", Some("until you release it".into())).waiting(),
        ],
    )
    .unwrap();
    w.answer_owner(1, &OwnerAnswer::Choice(1, None), "web", false)
        .unwrap();
    drop(w);
    let read = Store::open_read_only(&path).unwrap();

    let b = route(&read, "/owner", &Params::default()).body;
    assert!(!b.contains("Nothing waits on you."), "{b}");
    assert!(b.contains("<h2 id=\"told\">Told to wait</h2>"), "{b}");
    assert!(
        b.contains("<p class=\"question\">the owner chose to wait ("),
        "{b}"
    );
    assert!(
        b.contains("<input type=\"hidden\" name=\"release\" value=\"1\">"),
        "{b}"
    );
    assert!(!b.contains("the lawyer"), "{b}");
    // Not a question: the count of the menu is the questions'.
    assert!(!b.contains("Waiting on you <span class=\"count\">"), "{b}");
    for page in ["/todo", "/"] {
        let p = route(&read, page, &Params::default()).body;
        assert_eq!(
            p.matches("<a href=\"/owner#i1\">Release it on Waiting on you →</a>")
                .count(),
            1,
            "{page}: {p}"
        );
        assert!(!p.contains("/owner#i2"), "{page}: {p}");
    }
    let pt = route(&read, "/pt/owner", &Params::default()).body;
    assert!(pt.contains("Você mandou esperar"), "{pt}");
    assert!(pt.contains(">Liberar</button>"), "{pt}");

    let h = Headers {
        host: Some("127.0.0.1:7700".into()),
        origin: Some("http://127.0.0.1:7700".into()),
        fetch_site: Some("same-origin".into()),
        content_type: Some("application/x-www-form-urlencoded".into()),
        content_length: None,
    };
    let send = |body: &str| {
        post(
            "POST /owner HTTP/1.1",
            &h,
            &format!("token={}&{body}", form_token()),
            7700,
            || Ok(&read),
            || Store::open(&path, Actor::default()),
        )
    };
    // A pick is no go-ahead, and what waits outside is not released.
    let p = send("id=1&choice=a");
    assert_eq!(p.status, 400, "{}", p.body);
    assert!(p.body.contains("--release"), "{}", p.body);
    let p = send("id=2&release=1");
    assert_eq!(p.status, 400, "{}", p.body);
    assert_eq!(read.get_item(2).unwrap().status, Status::Blocked);

    let p = send("id=1&release=1&text=the+licenses+are+in");
    assert_eq!(p.status, 303, "{}", p.body);
    assert_eq!(p.location.as_deref(), Some("/owner?released=1"));
    let i = read.get_item(1).unwrap();
    assert_eq!((i.status, i.blocked_reason), (Status::Open, None));
    let body = i.body.unwrap();
    assert!(body.contains("Released by the owner ("), "{body}");
    assert!(body.ends_with("\nthe licenses are in"), "{body}");
    let after = route(&read, "/owner", &Params::parse("released=1")).body;
    assert!(
        after.contains("Released: <a href=\"/item/1\">#1</a> goes back to the to-do list"),
        "{after}"
    );
    assert!(!after.contains("Told to wait"), "{after}");
    assert!(after.contains("Nothing waits on you."), "{after}");
}

use super::*;
use nomd_core::{Actor, Choice, ItemPatch, Kept, NewItem, OwnerAnswer};

use crate::web::tests::{browser_form, form_db, get, send, store};

#[test]
fn item_page_shows_body_tags_and_history() {
    let s = store();
    let p = get(&s, "/item/1");
    assert_eq!(p.status, 200);
    assert!(p.body.contains("Write the &lt;parser&gt;"), "title escaped");
    assert!(!p.body.contains("<parser>"));
    assert!(p.body.contains("Needs <a href=\"/item/2\">#2</a> first."));
    assert!(p.body.contains("href=\"/items?tag=parser\""));
    assert!(p.body.contains("item create"));
    assert_eq!(get(&s, "/item/99").status, 404);
    assert_eq!(get(&s, "/nowhere").status, 404);
}

/// The resolution's heading says how the item stands (#405): done,
/// reopened since, or discarded after it was done or submitted, which
/// is not reopened.
#[test]
fn the_resolution_heading_follows_the_status() {
    let mut s = store();
    let holder = s.actor().holder();
    let kept = Kept::Nothing("nothing to keep".into());
    let finished = |s: &mut Store, title: &str| {
        let id = s.create_item(NewItem::new(Kind::Task, title)).unwrap();
        s.start_item(id, &holder).unwrap();
        s.finish_item(id, Some("Fixed in abc123"), Some(&kept))
            .unwrap();
        id
    };
    let done = finished(&mut s, "Done one");
    let reopened = finished(&mut s, "Reopened one");
    s.set_status(reopened, Status::Open, None).unwrap();
    let discarded = finished(&mut s, "Discarded one");
    s.set_status(discarded, Status::Discarded, None).unwrap();
    let heading = |s: &Store, target: &str| {
        let p = get(s, target);
        assert!(p.body.contains("Fixed in abc123"), "{target}");
        p.body
            .split("<h2>")
            .filter_map(|h| h.split_once("</h2>"))
            .map(|(h, _)| h.to_owned())
            .find(|h| {
                h.contains("ended")
                    || h.contains("done")
                    || h.contains("feito")
                    || h.contains("approved")
                    || h.contains("aprovado")
            })
            .unwrap()
    };
    assert_eq!(heading(&s, &format!("/item/{done}")), "How it ended");
    assert_eq!(
        heading(&s, &format!("/item/{reopened}")),
        "How it ended (before it was reopened)"
    );
    assert_eq!(
        heading(&s, &format!("/item/{discarded}")),
        "What was done (before it was discarded)"
    );
    assert_eq!(
        heading(&s, &format!("/pt/item/{discarded}")),
        "O que foi feito (antes de ser descartado)"
    );
    // Submitted for review and discarded: not reopened either.
    let submitted = s
        .create_item(NewItem::new(Kind::Task, "Submitted one"))
        .unwrap();
    s.start_item(submitted, &holder).unwrap();
    s.submit_review(submitted, Some("Fixed in abc123"), Some(&kept))
        .unwrap();
    s.set_status(submitted, Status::Discarded, None).unwrap();
    assert_eq!(
        heading(&s, &format!("/item/{submitted}")),
        "What was done (before it was discarded)"
    );
    // Returned from review: never ended, nor reopened (#619).
    let returned = s
        .create_item(NewItem::new(Kind::Task, "Returned one"))
        .unwrap();
    s.start_item(returned, &holder).unwrap();
    s.submit_review(returned, Some("Fixed in abc123"), Some(&kept))
        .unwrap();
    s.set_status(returned, Status::Open, Some("no test"))
        .unwrap();
    assert_eq!(
        heading(&s, &format!("/item/{returned}")),
        "Submitted for review (not approved)"
    );
    assert_eq!(
        heading(&s, &format!("/pt/item/{returned}")),
        "Enviado para revisão (não aprovado)"
    );
}

/// #847: an image the body or the resolution shows is not repeated under
/// Images; one they only link to, or name in code, is there.
#[test]
fn an_image_shown_in_the_text_is_not_repeated() {
    let mut s = store();
    let holder = s.actor().holder();
    let name = |n: u8| format!("00ff00ff00ff00f{n}-tela.png");
    let mut new = NewItem::new(Kind::Bug, "Broken page");
    new.body = Some(format!(
        "![before]({}) and [the page]({}) and `![x]({})`",
        name(0),
        name(2),
        name(3)
    ));
    let id = s.create_item(new).unwrap();
    for n in 0..5 {
        s.add_ref(id, RefKind::Image, &name(n)).unwrap();
    }
    s.start_item(id, &holder).unwrap();
    let kept = Kept::Nothing("nothing to keep".into());
    s.finish_item(id, Some(&format!("![after]({})", name(1))), Some(&kept))
        .unwrap();
    let p = get(&s, &format!("/item/{id}")).body;
    for n in 0..5 {
        let img = format!("<img src=\"/files/{}\"", name(n));
        assert_eq!(p.matches(&img).count(), 1, "{n}: {p}");
        let figure = format!("<figcaption><code>{}</code>", name(n));
        assert_eq!(p.contains(&figure), n >= 2, "{n}: {p}");
    }
}

/// A linked item reads `#N Kind: title` (#543), in the links and as
/// the parent, the kind translated in Portuguese.
#[test]
fn linked_items_say_their_kind() {
    let mut s = store();
    s.link(2, LinkKind::Related, 1).unwrap();
    let debt = s
        .create_item(NewItem::new(Kind::Debt, "Old reader"))
        .unwrap();
    s.link(debt, LinkKind::Blocks, 1).unwrap();
    let mut child = NewItem::new(Kind::Bug, "Crash on an empty file");
    child.parent_id = Some(1);
    let child = s.create_item(child).unwrap();

    let p = get(&s, "/item/1");
    assert!(
        p.body.contains(
            "<li>related to <a href=\"/item/2\">#2 Decision: Use SQLite for state</a> \
             <span class=\"badge st-open\">open</span> <form method=\"post\" \
             action=\"/item/1\" class=\"inline\">"
        ),
        "{}",
        p.body
    );
    assert!(p.body.contains(&format!(
        "<li>blocked by <a href=\"/item/{debt}\">#{debt} Debt: Old reader</a>"
    )));
    // The other side, and the parent.
    assert!(
        get(&s, "/item/2")
            .body
            .contains("<li>related to <a href=\"/item/1\">#1 Task: Write the &lt;parser&gt;</a>")
    );
    let p = get(&s, &format!("/item/{child}"));
    assert!(p.body.contains(
        "<dt>Parent</dt><dd><a href=\"/item/1\">#1 Task: Write the &lt;parser&gt;</a></dd>"
    ));

    let p = get(&s, "/pt/item/1");
    assert!(
        p.body.contains("#2 Decisão: Use SQLite for state</a>"),
        "{}",
        p.body
    );
    assert!(p.body.contains(&format!("#{debt} Dívida: Old reader</a>")));
    assert!(
        get(&s, &format!("/pt/item/{child}"))
            .body
            .contains("#1 Tarefa: Write the &lt;parser&gt;</a>")
    );
}

/// An item's page adds and removes its links (#667), in either
/// language.
#[test]
fn an_items_page_links_and_unlinks() {
    let (_dir, path) = form_db(&["Build on it", "Pick a storage"]);
    let read = Store::open_read_only(&path).unwrap();
    let send = |target: &str, body: &str| send(&read, target, body);
    let p = get(&read, "/pt/item/1").body;
    assert!(p.contains("<summary>Adicionar um link</summary>"), "{p}");
    assert!(p.contains("action=\"/pt/item/1\""), "{p}");
    let body = browser_form(&p, "link", 0, &[("rel", "blocked_by"), ("other", "#2")]);
    let r = send("/pt/item/1", &body);
    assert_eq!(
        r.location.as_deref(),
        Some("/pt/item/1?done=link#links"),
        "{}",
        r.body
    );
    let links = read.show(1).unwrap().links;
    assert_eq!(
        (
            links.len(),
            links[0].kind,
            links[0].outgoing,
            links[0].other_id
        ),
        (1, LinkKind::Blocks, false, 2)
    );
    // Again: the store's refusal, on the page.
    let r = send("/pt/item/1", &body);
    assert_eq!(r.status, 400);
    assert!(r.body.contains("Não foi alterado:"), "{}", r.body);

    let p = get(&read, "/item/1").body;
    let r = send("/item/1", &browser_form(&p, "unlink", 0, &[]));
    assert_eq!(
        r.location.as_deref(),
        Some("/item/1?done=unlink#links"),
        "{}",
        r.body
    );
    assert!(read.show(1).unwrap().links.is_empty());
    // A link of other items is not this page's to remove.
    let other = browser_form(&p, "unlink", 0, &[("src", "5"), ("dst", "6")]);
    assert_eq!(send("/item/1", &other).status, 400);
}

/// Discarded on its page, an item says what no longer waits on its blockers
/// (#920), until the link that keeps the order is there.
#[test]
fn an_items_page_says_what_its_discard_let_go() {
    let (_dir, path) = form_db(&["One", "Two", "Three"]);
    let mut w = Store::open(&path, Actor::default()).unwrap();
    w.link(1, LinkKind::Blocks, 2).unwrap();
    w.link(2, LinkKind::Blocks, 3).unwrap();
    let read = Store::open_read_only(&path).unwrap();
    let form = browser_form(&get(&read, "/item/2").body, "status", 0, &[]);
    let r = send(&read, "/item/2", &form);
    assert_eq!(
        r.location.as_deref(),
        Some("/item/2?done=status"),
        "{}",
        r.body
    );
    let said = "<a href=\"/item/3\">#3</a> no longer waits on <a href=\"/item/1\">#1</a>";
    let page = |target: &str| get(&read, target).body;
    let after = page("/item/2?done=status");
    assert!(after.contains(said), "{after}");
    assert!(page("/pt/item/2?done=status").contains("não espera mais"));
    assert!(!page("/item/2").contains(said));
    w.link(1, LinkKind::Blocks, 3).unwrap();
    assert!(!page("/item/2?done=status").contains(said));
}

/// A form of an item's page is checked against the item as the write
/// finds it, in its transaction (#667): the status it saw, said or
/// refused; only a move the page offers from the status the item is
/// in, never the go-ahead on what the owner told to wait (`/owner`'s);
/// the claim of exactly the holder it saw, not a subagent of the same
/// session that took it since; and Reviewed from the due date it saw.
#[test]
fn an_items_page_writes_only_over_what_it_saw() {
    let (_dir, path) = form_db(&["Publish", "Held", "Every week"]);
    let mut w = Store::open(&path, Actor::default()).unwrap();
    w.start_item(1, "cli").unwrap();
    w.ask_owner(
        1,
        "Publish now?",
        &[
            Choice::new("publish", None),
            Choice::new("wait", Some("until you release it".into())).waiting(),
        ],
    )
    .unwrap();
    w.answer_owner(1, &OwnerAnswer::Choice(1, None), "web", false)
        .unwrap();
    w.start_item(2, "session-9").unwrap();
    w.update_item(
        3,
        ItemPatch {
            due: Some(Some("2026-01-05".into())),
            every: Some(Some(7)),
            ..ItemPatch::default()
        },
    )
    .unwrap();
    let read = Store::open_read_only(&path).unwrap();
    let send = |id: i64, body: &str| send(&read, &format!("/item/{id}"), body);
    let page = |id: i64| get(&read, &format!("/item/{id}")).body;

    // Told to wait by the owner: released on `/owner` only, its own
    // page offering the discard alone; a forged unblock is refused.
    let p = page(1);
    assert!(!p.contains(">Unblock</button>"), "{p}");
    assert!(p.contains(">Discard</button>"), "{p}");
    for to in ["open", "in_progress", "blocked"] {
        let forged = browser_form(&p, "status", 0, &[("status", to), ("reason", "the vendor")]);
        let r = send(1, &forged);
        assert_eq!(r.status, 400, "{to}: {}", r.body);
        assert!(
            r.body.contains("release it on Waiting on you"),
            "{}",
            r.body
        );
    }
    let i = read.get_item(1).unwrap();
    assert!(i.waits_for_owner_release(), "{i:?}");

    // A status form that does not say what it saw is refused.
    let p = page(2);
    let r = send(2, &browser_form(&p, "status", 0, &[("from", "")]));
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(r.body.contains("does not say what status"), "{}", r.body);
    assert_eq!(read.get_item(2).unwrap().status, Status::InProgress);

    // The claim passed from session-9 to one of its subagents since
    // the page was made: the page's release is refused, and one that
    // names no holder too.
    w.release(2, None).unwrap();
    w.claim(2, "session-9/agent-1").unwrap();
    let r = send(2, &browser_form(&p, "release", 0, &[]));
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(
        r.body
            .contains("claimed by session-9/agent-1 now, not session-9"),
        "{}",
        r.body
    );
    let r = send(2, &browser_form(&p, "release", 0, &[("holder", "")]));
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(
        read.get_item(2).unwrap().claimed_by.as_deref(),
        Some("session-9/agent-1")
    );
    // From the page as it is now: let go.
    let r = send(2, &browser_form(&page(2), "release", 0, &[]));
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(read.get_item(2).unwrap().claimed_by, None);

    // Reviewed on a page made before an agent reviewed it: refused,
    // naming the due date, which stays the agent's; sent again from the
    // page that says so, it moves on from there.
    let p = page(3);
    assert!(p.contains("name=\"reviewed\""), "{p}");
    let agents = w.recurring_reviewed(3).unwrap();
    let r = send(3, &browser_form(&p, "edit", 0, &[("reviewed", "1")]));
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(
        r.body
            .contains("someone changed the due of #3 since this page was loaded"),
        "{}",
        r.body
    );
    assert_eq!(
        read.get_item(3).unwrap().due.as_deref(),
        Some(agents.as_str())
    );
    let r = send(3, &browser_form(&r.body, "edit", 0, &[]));
    assert_eq!(r.status, 303, "{}", r.body);
    let due = read.get_item(3).unwrap().due.unwrap();
    assert!(due > agents, "{due} after {agents}");
}

/// #859: the page of a closed item archives it and takes it back; an open
/// one has no such button, and a form sent for it all the same is refused.
#[test]
fn an_items_page_archives_a_closed_item() {
    let (_dir, path) = form_db(&["Ship it"]);
    let read = Store::open_read_only(&path).unwrap();
    let page = |lang: &str| get(&read, &format!("{lang}/item/1")).body;
    let archived = || read.get_item(1).unwrap().archived;
    let open = page("");
    assert!(!open.contains("rchive</button>"), "{open}");
    // Another form of the page, asking for the archive.
    let forged =
        |to: &str| browser_form(&open, "status", 0, &[]).replace("do=status", &format!("do={to}"));
    for (to, why) in [
        (
            "archive",
            "item 1 is open: only done or discarded items can be archived",
        ),
        ("unarchive", "item 1 is not archived"),
    ] {
        let r = send(&read, "/item/1", &forged(to));
        assert_eq!(r.status, 400, "{to}");
        assert!(r.body.contains(why), "{to}: {}", r.body);
    }

    Store::open(&path, Actor::default())
        .unwrap()
        .set_status(1, Status::Discarded, None)
        .unwrap();
    let p = page("");
    assert!(p.contains(">Archive</button>"), "{p}");
    assert!(!p.contains(">Unarchive</button>"), "{p}");
    assert!(page("/pt").contains(">Arquivar</button>"));
    let form = browser_form(&p, "archive", 0, &[]);
    let r = send(&read, "/item/1", &form);
    assert_eq!(
        r.location.as_deref(),
        Some("/item/1?done=archive"),
        "{}",
        r.body
    );
    assert!(archived());
    let said = get(&read, "/item/1?done=archive").body;
    assert!(said.contains("Archived: out of the lists"), "{said}");
    // The list has it only with the filter that includes the archived, which
    // the search box of every page sends.
    let listed = |q: &str| get(&read, &format!("/items?{q}")).body.contains("Ship it");
    assert!(!listed("closed=1"));
    assert!(listed("closed=1&archived=1"));
    let boxed = said.split("class=\"quick\">").nth(1).unwrap();
    let boxed = boxed.split("</form>").next().unwrap();
    let hidden: Vec<String> = ["closed", "archived"]
        .into_iter()
        .filter(|f| boxed.contains(&format!("name=\"{f}\" value=\"1\"")))
        .map(|f| format!("{f}=1"))
        .collect();
    assert!(listed(&format!("q=ship&{}", hidden.join("&"))), "{boxed}");
    // The page was open in another tab: archived already.
    let r = send(&read, "/item/1", &form);
    assert_eq!(r.status, 400);
    assert!(r.body.contains("item 1 is already archived"), "{}", r.body);

    // Made when the item was closed another way: refused.
    let done = form.replace("from=discarded", "from=done");
    let r = send(&read, "/item/1", &done);
    assert_eq!(r.status, 400);
    assert!(
        r.body.contains("#1 is discarded now, not done"),
        "{}",
        r.body
    );

    let p = page("");
    assert!(p.contains(">Unarchive</button>"), "{p}");
    assert!(!p.contains(">Archive</button>"), "{p}");
    assert!(page("/pt").contains(">Desarquivar</button>"));
    let r = send(&read, "/item/1", &browser_form(&p, "unarchive", 0, &[]));
    assert_eq!(
        r.location.as_deref(),
        Some("/item/1?done=unarchive"),
        "{}",
        r.body
    );
    assert!(!archived());
    assert_eq!(read.get_item(1).unwrap().status, Status::Discarded);
}

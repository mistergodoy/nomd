use super::*;
use nomd_core::Actor;

use crate::web::form::form_token;
use crate::web::post::post;
use crate::web::tests::{browser_form, form_db, form_headers, get, legacy_ref};

/// An item's edit form (#667): what the owner changed is written in
/// one write, as they typed it; what they did not touch is left as
/// it is now, even if an agent changed it after the page was made; a
/// field they changed that someone else changed in between is refused,
/// and the page keeps what they typed, so sending it again writes it.
#[test]
fn an_items_page_edits_it() {
    let (_dir, path) = form_db(&["Write the parser", "Other"]);
    let mut w = Store::open(&path, Actor::default()).unwrap();
    w.update_item(
        1,
        ItemPatch {
            body: Some(Some("First line".into())),
            add_tags: vec!["parser".into()],
            add_refs: vec![(RefKind::File, "src/a.rs".into())],
            ..ItemPatch::default()
        },
    )
    .unwrap();
    let read = Store::open_read_only(&path).unwrap();
    let send = |target: &str, body: &str| {
        post(
            &format!("POST {target} HTTP/1.1"),
            &form_headers(),
            body,
            7700,
            || Ok(&read),
            || Store::open(&path, Actor::default()),
        )
    };
    let page = get(&read, "/item/1").body;
    assert!(page.contains("<summary>Edit</summary>"), "{page}");
    assert!(
        page.contains("name=\"tag\" value=\"parser\" checked> parser</label>"),
        "{page}"
    );
    assert!(
        page.contains("name=\"tag\" value=\"search\"> search</label>"),
        "{page}"
    );

    // Unchanged: nothing is written.
    let p = send("/item/1", &browser_form(&page, "edit", 0, &[]));
    assert_eq!(
        p.location.as_deref(),
        Some("/item/1?done=same"),
        "{}",
        p.body
    );

    let p = send(
        "/item/1",
        &browser_form(
            &page,
            "edit",
            0,
            &[
                ("title", "Write the parser, fast"),
                ("body", "First line\r\nSecond, after #2"),
                ("priority", "1"),
                ("tag", "search"),
                ("files", "src/b.rs\r\n"),
            ],
        ),
    );
    assert_eq!(
        p.location.as_deref(),
        Some("/item/1?done=edit&cites=2"),
        "{}",
        p.body
    );
    let d = read.show(1).unwrap();
    assert_eq!(d.item.title, "Write the parser, fast");
    assert_eq!(d.item.body.as_deref(), Some("First line\nSecond, after #2"));
    assert_eq!(d.item.priority, 1);
    assert_eq!(d.tags, ["search"]);
    assert_eq!(d.refs, [(RefKind::File, "src/b.rs".to_owned())]);
    // A file is recorded from the root however it is typed (#722): one
    // the item has is not added again.
    let page = get(&read, "/item/1").body;
    for (files, done) in [
        ("src/b.rs\r\n./src/b.rs", "same"),
        ("src/b.rs\r\n./src/../src/c.rs", "edit"),
    ] {
        let p = send(
            "/item/1",
            &browser_form(&page, "edit", 0, &[("files", files)]),
        );
        assert_eq!(p.location, Some(format!("/item/1?done={done}")), "{files}");
    }
    assert_eq!(
        read.show(1).unwrap().refs,
        ["src/b.rs", "src/c.rs"].map(|f| (RefKind::File, f.to_owned()))
    );
    let after = get(&read, "/item/1?done=edit&cites=2").body;
    assert!(after.contains("<p class=\"done\">Saved.</p>"), "{after}");
    assert!(
        after.contains("cites <a href=\"/item/2\">#2</a> with no link"),
        "{after}"
    );

    // An agent changes the priority and the body after the page was
    // made; the owner changes the title and the body there.
    let page = get(&read, "/item/1").body;
    w.update_item(
        1,
        ItemPatch {
            priority: Some(4),
            body: Some(Some("The agent's body".into())),
            ..ItemPatch::default()
        },
    )
    .unwrap();
    let typed = [("title", "Parser"), ("body", "The owner's body")];
    let p = send("/item/1", &browser_form(&page, "edit", 0, &typed));
    assert_eq!(p.status, 400, "{}", p.body);
    assert!(
        p.body
            .contains("someone changed the body of #1 since this page was loaded"),
        "{}",
        p.body
    );
    // Nothing written; the page shows the item as it is, the owner's
    // text kept in the form, open.
    let i = read.get_item(1).unwrap();
    assert_eq!(
        (i.title.as_str(), i.body.as_deref()),
        ("Write the parser, fast", Some("The agent's body"))
    );
    assert!(p.body.contains("The agent&#39;s body"), "{}", p.body);
    assert!(
        p.body
            .contains("<textarea name=\"body\" rows=\"14\">\nThe owner&#39;s body"),
        "{}",
        p.body
    );
    assert!(p.body.contains("value=\"Parser\""), "{}", p.body);
    assert!(
        p.body.contains("<details class=\"act\" open><summary>Edit"),
        "{}",
        p.body
    );
    // Sent again from there: the owner's over the agent's, and the
    // priority the owner did not touch stays the agent's.
    let p = send("/item/1", &browser_form(&p.body, "edit", 0, &[]));
    assert_eq!(p.status, 303, "{}", p.body);
    let i = read.get_item(1).unwrap();
    assert_eq!(
        (i.title.as_str(), i.body.as_deref(), i.priority),
        ("Parser", Some("The owner's body"), 4)
    );

    // The same refusals as the owner's answers: another site, an old
    // token, a path that takes no form.
    let page = get(&read, "/item/1").body;
    let body = browser_form(&page, "edit", 0, &[("title", "Not mine")]);
    let mut cross = form_headers();
    cross.fetch_site = Some("cross-site".into());
    let p = post(
        "POST /item/1 HTTP/1.1",
        &cross,
        &body,
        7700,
        || Ok(&read),
        || Store::open(&path, Actor::default()),
    );
    assert_eq!(p.status, 403);
    let old = body.replacen(&format!("token={}", form_token()), "token=old", 1);
    assert_eq!(send("/item/1", &old).status, 403);
    assert_eq!(send("/item/one", &body).status, 405);
    assert_eq!(send("/items", &body).status, 405);
    assert_eq!(read.get_item(1).unwrap().title, "Parser");
    // Written as the CLI writes, with no session.
    let events: i64 = read
        .connection()
        .query_row(
            "SELECT count(*) FROM events WHERE target_id = '1' AND field = 'title'
                   AND session_id IS NULL AND new_value = 'Parser'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(events, 1);
}

/// A file with a secret is in the edit form masked (#498), as the page
/// lists it: the form sent untouched writes nothing, one that keeps its
/// line keeps the file, and taking its line off takes off the file.
#[test]
fn the_edit_form_masks_a_file_with_a_secret() {
    const PIN: &str = "password=73519";
    let (_dir, path) = form_db(&["Deploy"]);
    let mut w = Store::open(&path, Actor::default()).unwrap();
    legacy_ref(&w, RefKind::File, PIN);
    w.add_ref(1, RefKind::File, "src/a.rs").unwrap();
    let read = Store::open_read_only(&path).unwrap();
    let send = |body: &str| {
        post(
            "POST /item/1 HTTP/1.1",
            &form_headers(),
            body,
            7700,
            || Ok(&read),
            || Store::open(&path, Actor::default()),
        )
    };
    let files = |s: &Store| -> Vec<String> {
        s.show(1)
            .unwrap()
            .refs
            .into_iter()
            .map(|(_, v)| v)
            .collect()
    };
    let page = get(&read, "/item/1").body;
    assert!(!page.contains(PIN), "{page}");
    let masked = "password=[secret: a password or token assigned to a name]";
    assert!(
        page.contains(&format!(
            "<textarea name=\"files\" rows=\"2\">\n{masked}\nsrc/a.rs</textarea>"
        )),
        "{page}"
    );

    let p = send(&browser_form(&page, "edit", 0, &[]));
    assert_eq!(
        p.location.as_deref(),
        Some("/item/1?done=same"),
        "{}",
        p.body
    );
    assert_eq!(files(&read), [PIN, "src/a.rs"]);

    let typed = format!("{masked}\r\nsrc/a.rs\r\nsrc/b.rs");
    let p = send(&browser_form(&page, "edit", 0, &[("files", &typed)]));
    assert_eq!(
        p.location.as_deref(),
        Some("/item/1?done=edit"),
        "{}",
        p.body
    );
    assert_eq!(files(&read), [PIN, "src/a.rs", "src/b.rs"]);

    let page = get(&read, "/item/1").body;
    let p = send(&browser_form(&page, "edit", 0, &[("files", "src/b.rs")]));
    assert_eq!(
        p.location.as_deref(),
        Some("/item/1?done=edit"),
        "{}",
        p.body
    );
    assert_eq!(files(&read), ["src/b.rs"]);
}

/// A file with a secret, masked in the edit form (#498), is still
/// told apart: another value under the same mask, written since the
/// page was made, refuses taking its line off, as any change someone
/// else made. What the owner typed comes back masked after a refusal:
/// a file with a secret, which is then typed again rather than written
/// as the mask, and a secret in the text the store refused.
#[test]
fn the_edit_form_sees_a_secret_changed_under_its_mask() {
    const PIN: &str = "password=73519";
    const NEW_PIN: &str = "password=28406";
    const TOKEN: &str = "token=zq7391xw";
    let (_dir, path) = form_db(&["Deploy"]);
    let mut w = Store::open(&path, Actor::default()).unwrap();
    let files_patch = |add: &[&str], remove: &[&str]| ItemPatch {
        add_refs: add.iter().map(|f| (RefKind::File, (*f).into())).collect(),
        remove_refs: remove
            .iter()
            .map(|f| (RefKind::File, (*f).into()))
            .collect(),
        ..ItemPatch::default()
    };
    legacy_ref(&w, RefKind::File, PIN);
    w.update_item(1, files_patch(&["src/a.rs"], &[])).unwrap();
    let read = Store::open_read_only(&path).unwrap();
    let send = |body: &str| {
        post(
            "POST /item/1 HTTP/1.1",
            &form_headers(),
            body,
            7700,
            || Ok(&read),
            || Store::open(&path, Actor::default()),
        )
    };
    let files = |s: &Store| -> Vec<String> {
        s.show(1)
            .unwrap()
            .refs
            .into_iter()
            .map(|(_, v)| v)
            .collect()
    };
    let leaks = |page: &str| {
        [PIN, NEW_PIN, TOKEN, "hunter22"]
            .iter()
            .any(|s| page.contains(s))
    };

    // Another value under the same mask since the page was made: the
    // line taken off is refused, and the new value stays.
    let page = get(&read, "/item/1").body;
    w.update_item(1, files_patch(&[], &[PIN])).unwrap();
    legacy_ref(&w, RefKind::File, NEW_PIN);
    let p = send(&browser_form(&page, "edit", 0, &[("files", "src/a.rs")]));
    assert_eq!(p.status, 400, "{}", p.body);
    assert!(
        p.body
            .contains("someone changed the files of #1 since this page was loaded"),
        "{}",
        p.body
    );
    assert!(!leaks(&p.body), "{}", p.body);
    assert_eq!(files(&read), [NEW_PIN, "src/a.rs"]);
    // Sent again from there, the change seen: the owner's over it.
    let p = send(&browser_form(&p.body, "edit", 0, &[]));
    assert_eq!(p.status, 303, "{}", p.body);
    assert_eq!(files(&read), ["src/a.rs"]);

    // A file with a secret typed while someone else changed the
    // files: refused, and it comes back masked.
    let page = get(&read, "/item/1").body;
    w.update_item(1, files_patch(&["src/c.rs"], &[])).unwrap();
    let typed = format!("src/a.rs\r\n{TOKEN}");
    let p = send(&browser_form(&page, "edit", 0, &[("files", &typed)]));
    assert_eq!(p.status, 400, "{}", p.body);
    assert!(
        p.body.contains("someone changed the files of #1"),
        "{}",
        p.body
    );
    assert!(!leaks(&p.body), "{}", p.body);
    let masked = "token=[secret: a password or token assigned to a name]";
    assert!(
        p.body.contains(&format!("\nsrc/a.rs\n{masked}</textarea>")),
        "{}",
        p.body
    );
    // Sent again as it is, the mask is no file of the item's: refused,
    // not written as the mask.
    let p = send(&browser_form(&p.body, "edit", 0, &[]));
    assert_eq!(p.status, 400, "{}", p.body);
    assert!(
        p.body
            .contains("is masked, and #1 has no file under that mask now"),
        "{}",
        p.body
    );
    assert!(!leaks(&p.body), "{}", p.body);
    assert_eq!(files(&read), ["src/a.rs", "src/c.rs"]);
    // A secret in quotes beside a mask: the reason quotes the line, with
    // the quotes escaped, and does not show it.
    let typed = "src/a.rs\r\nsrc/c.rs\r\n[secret: x] password=\"hunter22 horse\"";
    let r = send(&browser_form(&p.body, "edit", 0, &[("files", typed)]));
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(r.body.contains("is masked, and #1 has no"), "{}", r.body);
    assert!(!leaks(&r.body) && !r.body.contains("horse"), "{}", r.body);
    // A private key pasted there, its lines files to the form: none of
    // them comes back, the short last one included, and the item's files
    // stay in the form.
    let stale = get(&read, "/item/1").body;
    w.update_item(1, files_patch(&["src/d.rs"], &[])).unwrap();
    let line = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC";
    for footer in ["\r\n-----END PRIVATE KEY-----", ""] {
        let typed = format!(
            "src/a.rs\r\n-----BEGIN PRIVATE KEY-----\r\n{line}\r\nqL7xZw=={footer}\r\nsrc/c.rs"
        );
        let r = send(&browser_form(&stale, "edit", 0, &[("files", &typed)]));
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(!r.body.contains(line), "{}", r.body);
        assert!(!r.body.contains("qL7xZw"), "{}", r.body);
        assert!(
            r.body
                .contains("\n[secret: a private key]\nsrc/a.rs\nsrc/c.rs</textarea>"),
            "{}",
            r.body
        );
    }
    w.update_item(1, files_patch(&[], &["src/d.rs"])).unwrap();
    // Typed again: refused by the store (#325), and masked again.
    let typed = format!("src/a.rs\r\nsrc/c.rs\r\n{TOKEN}");
    let p = send(&browser_form(&p.body, "edit", 0, &[("files", &typed)]));
    assert_eq!(p.status, 400, "{}", p.body);
    assert!(
        p.body
            .contains("the reference looks like it holds a secret"),
        "{}",
        p.body
    );
    assert!(!leaks(&p.body), "{}", p.body);
    assert_eq!(files(&read), ["src/a.rs", "src/c.rs"]);

    // A secret in the body, which the store refuses: it comes back
    // masked, and the error names no value.
    let page = get(&read, "/item/1").body;
    let body = "Deploy with password=hunter22";
    let p = send(&browser_form(&page, "edit", 0, &[("body", body)]));
    assert_eq!(p.status, 400, "{}", p.body);
    assert!(
        p.body.contains("looks like it holds a secret"),
        "{}",
        p.body
    );
    assert!(!leaks(&p.body), "{}", p.body);
    assert!(
        p.body
            .contains("<textarea name=\"body\" rows=\"14\">\nDeploy with password=[secret: "),
        "{}",
        p.body
    );
    assert_eq!(read.get_item(1).unwrap().body, None);
    // Sent again as it is, the mask is not written either (#725).
    let p = send(&browser_form(&p.body, "edit", 0, &[]));
    assert_eq!(p.status, 400, "{}", p.body);
    assert!(p.body.contains("the body still has the mask"), "{}", p.body);
    assert_eq!(read.get_item(1).unwrap().body, None);
}

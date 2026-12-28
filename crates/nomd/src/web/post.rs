//! A form sent to the page (#591, #667, #717, #906): what it is refused for, what
//! it writes, and the page it goes back to.
//!
//! A form is refused unless the `Host` is this machine's, an `Origin` (if
//! sent) is this page's, a `Sec-Fetch-Site` (if sent) is same-origin or none
//! (an address typed in), the body is a urlencoded form, and the form's token
//! is the one this process put in the page (random per process: another site
//! cannot read it). A good one redirects to the page again (303), which says
//! what it did; a refused one shows the page with why, an item's, a rule's or
//! a workflow's edit form with what was typed, a secret in it masked.

use std::borrow::{Borrow, Cow};

use nomd_core::{OwnerAnswer, Store, secrets};

use super::form::{Refused, form_token};
use super::http::{Headers, host_ok};
use super::i18n::{self, Lang};
use super::item::item_change;
use super::owner::owner_answer;
use super::query::{Params, decode};
use super::rules::rule_change;
use super::workflows::workflow_change;
use super::{Page, route_with};

/// What a POST is refused with on any other path, and a method other
/// than GET, HEAD and POST anywhere.
pub(super) const ONLY_FORMS: &str = "nomd web reads (GET), and writes only through the forms of /owner, /rules, /workflows and /item/N (POST)";

/// The pages with forms, which take a POST.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormPage {
    /// `/owner`: the owner's answers.
    Owner,
    /// `/rules`: a change to a rule (#717).
    Rules,
    /// `/workflows`: a change to a workflow (#906).
    Workflows,
    /// `/item/N`: a change to the item.
    Item(i64),
}

impl FormPage {
    /// The page at `path` (without its language's prefix), if it takes a
    /// POST.
    fn of(path: &str) -> Option<FormPage> {
        match path.trim_end_matches('/') {
            "/owner" => Some(FormPage::Owner),
            "/rules" => Some(FormPage::Rules),
            "/workflows" => Some(FormPage::Workflows),
            p => p
                .strip_prefix("/item/")
                .and_then(|n| n.parse().ok())
                .map(FormPage::Item),
        }
    }
}

/// A POST: a form of one of [`FormPage`]'s pages ([`form_sent`]), written
/// through a store `writes` opens for it ([`write()`]). Another path is
/// refused (405), and so is a database `store` does not open for reading:
/// opened for writing, one a newer nomd reindexed would be reindexed back
/// (#429).
pub(super) fn post<S: Borrow<Store>>(
    request_line: &str,
    h: &Headers,
    body: &str,
    port: u16,
    store: impl FnOnce() -> std::result::Result<S, Page>,
    writes: impl FnOnce() -> nomd_core::Result<Store>,
) -> Page {
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let (path, _) = target.split_once('?').unwrap_or((target, ""));
    let path = decode(path);
    let (lang, page) = i18n::of_path(&path);
    let Some(page) = FormPage::of(page) else {
        return Page::plain(405, ONLY_FORMS);
    };
    let form = match form_sent(h, body, port) {
        Ok(form) => form,
        Err(refused) => return refused,
    };
    let store = match store() {
        Ok(store) => store,
        Err(refused) => return refused,
    };
    match write(page, &form, lang, writes) {
        Ok(to) => Page::redirect(&to),
        Err(e) => {
            // Why, masked: an error may quote what the form carried (a
            // value it could not read), and the page shows no secret (#498).
            let refused = Refused {
                why: masked_why(&e.to_string(), &form),
                form: &form,
            };
            let mut page = route_with(store.borrow(), &path, &Params::default(), Some(&refused));
            if page.status == 200 {
                page.status = 400;
            }
            page
        }
    }
}

/// The form a POST carries, or the page it is refused with: from another
/// host, origin or site (403), with a body that is not a form's (400), or
/// with a token that is not this process's (403: the page is loaded again and
/// the form sent from it).
fn form_sent(h: &Headers, body: &str, port: u16) -> std::result::Result<Params, Page> {
    if !host_ok(h.host.as_deref(), port) {
        return Err(Page::plain(403, "unexpected Host header"));
    }
    let host = h.host.as_deref().unwrap_or_default().to_ascii_lowercase();
    // What the browser says of where the form was: this page's site, or
    // typed in (`none`); unsaid by an older browser.
    let same_site = h
        .fetch_site
        .as_deref()
        .map(|s| matches!(s.to_ascii_lowercase().as_str(), "same-origin" | "none"));
    // Pages go out with `no-referrer`, so a browser sends `Origin: null`
    // for the page's own form: taken only when the browser says it is
    // from this site.
    let origin_ok = match h.origin.as_deref() {
        None => true,
        Some("null") => same_site == Some(true),
        Some(o) => o.eq_ignore_ascii_case(&format!("http://{host}")),
    };
    if same_site == Some(false) || !origin_ok {
        return Err(Page::plain(403, "the form comes from another site"));
    }
    if !h.content_type.as_deref().is_some_and(is_form) {
        return Err(Page::plain(400, "expected the page's form"));
    }
    let form = Params::parse(body);
    if form.get("token") != Some(form_token()) {
        return Err(Page::plain(
            403,
            "the form is from an earlier nomd web: reload the page and send it again",
        ));
    }
    Ok(form)
}

/// Writes what `form`, sent from `page`, asks for, through the store `writes`
/// opens, and gives the address to go back to, which says what was done: the
/// page's, in the language it was in.
fn write(
    page: FormPage,
    form: &Params,
    lang: Lang,
    writes: impl FnOnce() -> nomd_core::Result<Store>,
) -> nomd_core::Result<String> {
    let done = match page {
        FormPage::Owner => {
            let (id, given) = owner_answer(form)?;
            writes()?.answer_owner(id, &given, "web", false)?;
            if matches!(given, OwnerAnswer::Release(_)) {
                format!("/owner?released={id}")
            } else {
                format!("/owner?answered={id}#i{id}")
            }
        }
        FormPage::Rules => writes()?.atomically(|w| rule_change(w, form))?,
        FormPage::Workflows => writes()?.atomically(|w| workflow_change(w, form))?,
        // Read, checked against what the form was made from and written
        // in one transaction: no other writer lands in between.
        FormPage::Item(id) => {
            let mut w = writes()?;
            w.set_on_web();
            let done = w.atomically(|w| item_change(w, id, form))?;
            format!("/item/{id}?{done}")
        }
    };
    Ok(format!("{}{done}", lang.prefix()))
}

/// Whether a `Content-Type` is a urlencoded form: that media type, any
/// case, with parameters after a `;` or none, and nothing else glued to
/// it.
fn is_form(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("application/x-www-form-urlencoded")
}

/// Why a form was refused, masked (#498): an error may quote what the form
/// carried. What it quotes with `{:?}` has its quotes escaped, where the
/// detector no longer reads the value whole, so each text of the form with
/// a secret, and each line of it, is masked first as it was typed.
fn masked_why(why: &str, form: &Params) -> String {
    let quoted = |s: &str| {
        let s = format!("{s:?}");
        s[1..s.len() - 1].to_owned()
    };
    let mut why = why.to_owned();
    for (_, value) in &form.0 {
        for text in std::iter::once(value.as_str()).chain(value.lines()) {
            let text = text.trim();
            if let Cow::Owned(masked) = secrets::mask(text) {
                why = why
                    .replace(&quoted(text), &quoted(&masked))
                    .replace(text, &masked);
            }
        }
    }
    secrets::mask(&why).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::tests::{browser_form, form_db, form_headers, get, send_with};

    /// A form's body is a urlencoded form by its media type alone (#667):
    /// any case, with parameters or none, but nothing glued to the name.
    #[test]
    fn a_form_is_its_media_type_alone() {
        for ok in [
            "application/x-www-form-urlencoded",
            "Application/X-WWW-Form-Urlencoded; charset=UTF-8",
            " application/x-www-form-urlencoded ;charset=utf-8",
        ] {
            assert!(is_form(ok), "{ok}");
        }
        for no in [
            "application/x-www-form-urlencodedx",
            "application/x-www-form-urlencoded-evil; charset=UTF-8",
            "application/x-www-form-urlencoded,text/plain",
            "multipart/form-data",
            "text/plain",
            "",
        ] {
            assert!(!is_form(no), "{no}");
        }
        let (_dir, path) = form_db(&["Write the parser"]);
        let read = Store::open_read_only(&path).unwrap();
        let body = browser_form(
            &get(&read, "/item/1").body,
            "edit",
            0,
            &[("title", "Not mine")],
        );
        let mut glued = form_headers();
        glued.content_type = Some("application/x-www-form-urlencodedx".into());
        let p = send_with(&glued, &read, "/item/1", &body);
        assert_eq!(p.status, 400);
        assert_eq!(read.get_item(1).unwrap().title, "Write the parser");
    }
}

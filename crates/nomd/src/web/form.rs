//! The forms of the pages (#591, #667): which take a POST, what one is refused
//! for, and the fields it carries to tell what changed since.
//!
//! A form is refused unless the
//! `Host` is this machine's, an `Origin` (if sent) is this page's, a
//! `Sec-Fetch-Site` (if sent) is same-origin, the body is a urlencoded
//! form, and the form's token is the one this process put in the page
//! (random per process: another site cannot read it). A good one
//! redirects to the page again (303), which says what it did; a refused
//! one shows the page with why, an item's or a rule's edit form with what was
//! typed; a secret in it comes back masked, and the mask, sent again, is
//! refused, not written (#725).

use std::borrow::{Borrow, Cow};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::OnceLock;

use nomd_core::{Error, OwnerAnswer, Store, secrets};

use super::http::{Headers, host_ok};
use super::item::item_change;
use super::owner::owner_answer;
use super::query::{Params, decode};
use super::rules::rule_change;
use super::{Page, route_with};

/// What a POST is refused with on any other path, and a method other
/// than GET, HEAD and POST anywhere.
pub(super) const ONLY_FORMS: &str =
    "nomd web reads (GET), and writes only through the forms of /owner, /rules and /item/N (POST)";

/// The pages that take a POST, their forms' (#591, #667).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormPage {
    /// `/owner`: the owner's answers.
    Owner,
    /// `/rules`: a change to a rule (#717).
    Rules,
    /// `/item/N`: a change to the item.
    Item(i64),
}

impl FormPage {
    /// The page `path` names, in either language, if it takes a POST.
    fn of(path: &str) -> Option<FormPage> {
        let path = match path.strip_prefix("/pt") {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => rest,
            _ => path,
        };
        match path.trim_end_matches('/') {
            "/owner" => Some(FormPage::Owner),
            "/rules" => Some(FormPage::Rules),
            p => p
                .strip_prefix("/item/")
                .and_then(|n| n.parse().ok())
                .map(FormPage::Item),
        }
    }
}

/// A form sent and refused (#667): why, and what it carried, for the page
/// to show again with it.
pub(super) struct Refused<'a> {
    pub(super) why: String,
    pub(super) form: &'a Params,
}

/// A POST (#591, #667): a form of `/owner`, `/rules` or an item's page, written
/// through a store `writes` opens for it. Anything else is refused:
/// another path (405), another host, origin or site (403), a body that
/// is not the form, or a token that is not this process's (the page is
/// reloaded and the form sent again). So is a database `store` does not
/// open for reading: opened for writing, one a newer nomd reindexed would
/// be reindexed back (#429).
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
    let Some(to) = FormPage::of(&path) else {
        return Page::plain(405, ONLY_FORMS);
    };
    if !host_ok(h.host.as_deref(), port) {
        return Page::plain(403, "unexpected Host header");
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
        return Page::plain(403, "the form comes from another site");
    }
    if !h.content_type.as_deref().is_some_and(is_form) {
        return Page::plain(400, "expected the page's form");
    }
    let form = Params::parse(body);
    if form.get("token") != Some(form_token()) {
        return Page::plain(
            403,
            "the form is from an earlier nomd web: reload the page and send it again",
        );
    }
    let store = match store() {
        Ok(store) => store,
        Err(refused) => return refused,
    };
    let lang = if path.starts_with("/pt/") { "/pt" } else { "" };
    let written = match to {
        FormPage::Owner => owner_answer(&form).and_then(|(id, given)| {
            let mut w = writes()?;
            w.answer_owner(id, &given, "web", false)?;
            Ok(if matches!(given, OwnerAnswer::Release(_)) {
                format!("{lang}/owner?released={id}")
            } else {
                format!("{lang}/owner?answered={id}#i{id}")
            })
        }),
        FormPage::Rules => writes()
            .and_then(|mut w| w.atomically(|w| rule_change(w, &form)))
            .map(|to| format!("{lang}{to}")),
        // Read, checked against what the form was made from and written
        // in one transaction: no other writer lands in between.
        FormPage::Item(id) => writes()
            .and_then(|mut w| {
                w.set_on_web();
                w.atomically(|w| item_change(w, id, &form))
            })
            .map(|done| format!("{lang}/item/{id}?{done}")),
    };
    match written {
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

/// The token the forms of this process carry (#591): random, so a page of
/// another site cannot send an answer it could not read.
pub(super) fn form_token() -> &'static str {
    static TOKEN: OnceLock<String> = OnceLock::new();
    TOKEN.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut out = String::new();
        for n in 0..2u8 {
            // A fresh random key each time (std's hash seed).
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u8(n);
            h.write_u32(std::process::id());
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default(),
            );
            let _ = write!(out, "{:016x}", h.finish());
        }
        out
    })
}

/// A text of a form as the item's field reads (#667): a browser sends the
/// line breaks of a `<textarea>` as CRLF, and a value comes trimmed, as the
/// store keeps it.
pub(super) fn form_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned()
}

/// Lines as a set: sorted, without repeats, one per line.
pub(super) fn line_set<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    lines
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join("\n")
}

/// How many masked secrets `text` shows.
fn masks_in(text: &str) -> usize {
    text.matches(secrets::MASK_PREFIX).count()
}

/// What a refused form carries beside a text field that comes back masked
/// (#725): how many of the masks in it the owner wrote themselves (a text
/// may quote one, or hold one from an import), for [`refuse_left_mask`] to
/// tell those that stand for a secret they typed. `value` is the field as
/// sent and `masked` as shown again. The number stays until the form is
/// taken: sent again as it came, the masks are plain text. Empty when no
/// secret was masked.
pub(super) fn left_mask_input(field: &str, value: &str, masked: &str, form: &Params) -> String {
    let own = form
        .get(&format!("masked_{field}"))
        .and_then(|n| n.parse::<usize>().ok())
        .or_else(|| {
            // One that ran into a mask already there is masked with it.
            (value != masked).then(|| masks_in(value).min(masks_in(masked).saturating_sub(1)))
        });
    own.map_or_else(String::new, |n| {
        format!("<input type=\"hidden\" name=\"masked_{field}\" value=\"{n}\">")
    })
}

/// Refuses a text `field` sent again with the mask a refusal put in the
/// place of a secret ([`left_mask_input`], #725): it would be written as if
/// the owner had typed it. The files of an item have their own check
/// ([`edit_patch`](super::item_edit::edit_patch)).
pub(super) fn refuse_left_mask(field: &str, value: &str, form: &Params) -> nomd_core::Result<()> {
    let own = form
        .get(&format!("masked_{field}"))
        .and_then(|n| n.parse::<usize>().ok());
    if own.is_some_and(|own| masks_in(value) > own) {
        return Err(Error::Invalid(format!(
            "the {field} still has the mask ({}…]) shown in place of a secret you typed: write \
             it without the secret, and take the mask off",
            secrets::MASK_PREFIX
        )));
    }
    Ok(())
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

/// A text as the form carries it beside a field ([`was`]), 16 hex digits,
/// keyed at random once per process: a form is this process's (another's
/// is refused by its token), and what a field holds, a file with a secret
/// included (#498), cannot be tried against it outside the process.
pub(super) fn fingerprint(text: &str) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    static KEYS: OnceLock<RandomState> = OnceLock::new();
    let mut h = KEYS.get_or_init(RandomState::new).build_hasher();
    h.write(text.as_bytes());
    format!("{:016x}", h.finish())
}

/// What the form carries beside a field (`was_`, #667): the fingerprint of
/// the text it shows in the field, to tell what the owner changed, then
/// that of what the item holds there, to tell what someone else changed
/// since. They differ only for files with a secret, shown masked (#498).
pub(super) fn was(shown: &str, held: &str) -> String {
    format!("{}{}", fingerprint(shown), fingerprint(held))
}

/// A `was_` sent back ([`was`]), as its two fingerprints: of what the
/// form showed and of what the item held. One that is not of this shape
/// (a form not made by the page) matches no text.
pub(super) fn was_parts(was: &str) -> (&str, &str) {
    match (was.get(..16), was.get(16..)) {
        (Some(shown), Some(held)) if held.len() == 16 => (shown, held),
        _ => ("", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::Actor;

    use crate::web::tests::{browser_form, form_db, form_headers, get};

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
        let p = post(
            "POST /item/1 HTTP/1.1",
            &glued,
            &body,
            7700,
            || Ok(&read),
            || Store::open(&path, Actor::default()),
        );
        assert_eq!(p.status, 400);
        assert_eq!(read.get_item(1).unwrap().title, "Write the parser");
    }
}

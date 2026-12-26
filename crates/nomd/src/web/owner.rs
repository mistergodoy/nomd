//! `/owner` (#554): the items that wait on the owner, each with its question
//! and a form to answer it (`Store::answer_owner`), and those the owner told
//! to wait (#664, an alternative that keeps the item waiting), each with a
//! form to release it, through the same path.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use nomd_core::{Choice, Error, Item, OwnerAnswer, Status, Store};

use super::Res;
use super::form::form_token;
use super::i18n::{t, tf};
use super::layout::{esc, layout};
use super::query::Params;

/// The item and the answer of the form of `/owner`: `choice` is a letter,
/// or `other` with `text` (what the owner wants instead); with a letter,
/// `text` is what they add. `release`: the go-ahead on an item the owner
/// told to wait (#664), with what they add in `text`, if anything.
pub(super) fn owner_answer(form: &Params) -> nomd_core::Result<(i64, OwnerAnswer)> {
    let id = form
        .get("id")
        .and_then(|v| v.parse::<i64>().ok())
        .ok_or_else(|| Error::Invalid("the form names no item".into()))?;
    let text = form.get("text").map(str::to_owned);
    if form.get("release").is_some() {
        return Ok((id, OwnerAnswer::Release(text)));
    }
    let given = match form.get("choice") {
        Some("other") | None => match text {
            Some(t) => OwnerAnswer::Other(t),
            None => {
                return Err(Error::Invalid(
                    "pick an alternative, or write what you want instead".into(),
                ));
            }
        },
        Some(letter) => match Choice::index(letter) {
            Some(i) => OwnerAnswer::Choice(i, text),
            None => return Err(Error::Invalid(format!("no alternative {letter:?}"))),
        },
    };
    Ok((id, given))
}

/// `/owner` (#554): what waits on the owner, each item with its question
/// and a form with its alternatives, "something else" and a text; sent, it
/// is written through the store (`post`). Then what the owner told to wait
/// (#664), each with a form to release it. `answered`: the item just
/// answered; `released`: the one just released; `refused`: why the last
/// answer was not taken.
pub(super) fn owner(store: &Store, q: &Params, refused: Option<&str>) -> Res {
    let waiting = store.awaiting_owner()?;
    let told = store.owner_waits()?;
    let mut c = String::new();
    if let Some(why) = refused {
        let _ = write!(
            c,
            "<p class=\"error\">{} {}</p>",
            t("The answer was not recorded:"),
            esc(why)
        );
    }
    if let Some(id) = q.get("answered").and_then(|v| v.parse::<i64>().ok()) {
        let link = format!("<a href=\"/item/{id}\">#{id}</a>");
        // An alternative that keeps it waiting left it blocked (#595).
        let waits = store
            .get_item(id)
            .is_ok_and(|i| i.status == Status::Blocked);
        let said = if waits {
            tf(
                "Answer recorded: {} waits, out of the to-do list until you release it below, \
                 with your answer in its body.",
                &[&link],
            )
        } else {
            tf(
                "Answer recorded: {} goes back to the to-do list, with your answer in its body.",
                &[&link],
            )
        };
        let _ = write!(c, "<p class=\"done\">{said}</p>");
    }
    if let Some(id) = q.get("released").and_then(|v| v.parse::<i64>().ok()) {
        let _ = write!(
            c,
            "<p class=\"done\">{}</p>",
            tf(
                "Released: {} goes back to the to-do list, with your release in its body.",
                &[&format!("<a href=\"/item/{id}\">#{id}</a>")]
            )
        );
    }
    if waiting.is_empty() && told.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("Nothing waits on you."));
    }
    for i in &waiting {
        let _ = write!(
            c,
            "<article class=\"card owner\" id=\"i{0}\"><h3><a href=\"/item/{0}\">#{0}</a> {1}</h3>\
             <p class=\"question\">{2}</p>",
            i.id,
            esc(&i.title),
            esc(i.blocked_reason.as_deref().unwrap_or(""))
        );
        if let Some(by) = &i.claimed_by {
            let _ = write!(
                c,
                "<p class=\"note\">{}</p>",
                tf("asked by {}", &[&esc(by)])
            );
        }
        let _ = write!(
            c,
            "<form method=\"post\" action=\"/owner\" class=\"answer\">\
             <input type=\"hidden\" name=\"token\" value=\"{}\">\
             <input type=\"hidden\" name=\"id\" value=\"{}\"><fieldset>",
            form_token(),
            i.id
        );
        for (n, ch) in i.choices.iter().enumerate() {
            let letter = Choice::letter(n);
            let _ = write!(
                c,
                "<label class=\"choice\"><input type=\"radio\" name=\"choice\" value=\"{letter}\" \
                 required> <b>{letter}) {}</b>",
                esc(&ch.label)
            );
            if let Some(text) = &ch.text {
                let _ = write!(c, " {}", esc(text));
            }
            if ch.wait {
                let _ = write!(
                    c,
                    " <span class=\"badge\">{}</span>",
                    t("keeps it waiting, out of the to-do list")
                );
            }
            c.push_str("</label>");
        }
        let _ = write!(
            c,
            "<label class=\"choice\"><input type=\"radio\" name=\"choice\" value=\"other\"> \
             <b>{}</b></label></fieldset>\
             <textarea name=\"text\" rows=\"2\" placeholder=\"{}\" aria-label=\"{}\"></textarea>\
             <button type=\"submit\">{}</button></form></article>",
            t("Something else"),
            t("What you add to it, or what you want instead"),
            t("Your answer"),
            t("Answer")
        );
    }
    // What the owner told to wait (#664): out of the to-do list, held by
    // no one, until released here.
    if !told.is_empty() {
        let _ = write!(
            c,
            "<h2 id=\"told\">{}</h2><p class=\"note\">{}</p>",
            t("Told to wait"),
            t(
                "Items you told to wait, out of the to-do list until you release them. \
                 Released, an item goes back to the to-do list, with what you add in its body."
            )
        );
    }
    for i in &told {
        let _ = write!(
            c,
            "<article class=\"card owner\" id=\"i{0}\"><h3><a href=\"/item/{0}\">#{0}</a> {1}</h3>\
             <p class=\"question\">{2}</p>\
             <form method=\"post\" action=\"/owner\" class=\"answer\">\
             <input type=\"hidden\" name=\"token\" value=\"{3}\">\
             <input type=\"hidden\" name=\"id\" value=\"{0}\">\
             <input type=\"hidden\" name=\"release\" value=\"1\">\
             <textarea name=\"text\" rows=\"2\" placeholder=\"{4}\" aria-label=\"{5}\"></textarea>\
             <button type=\"submit\">{6}</button></form></article>",
            i.id,
            esc(&i.title),
            esc(i.blocked_reason.as_deref().unwrap_or("")),
            form_token(),
            t("What you add, for whoever takes it (optional)"),
            t("Your answer"),
            t("Release")
        );
    }
    Ok(layout(
        store,
        t("Waiting on you"),
        "owner",
        t(
            "Questions the agents left for you, each with its alternatives. Your answer is \
           written to the item, which goes back to the to-do list, or waits out of it with an \
           alternative that keeps it waiting, until you release it; something else sends the \
           proposal back to be made again.",
        ),
        &c,
    ))
}

/// Of `items`, those the owner told to wait (#664), by id, each with the
/// link to where it is released: it goes under the item in the lists of
/// what waits on something outside.
pub(super) fn release_links(items: &[&Item]) -> BTreeMap<i64, String> {
    items
        .iter()
        .filter(|i| i.waits_for_owner_release())
        .map(|i| {
            (
                i.id,
                format!(
                    "<a href=\"/owner#i{}\">{}</a>",
                    i.id,
                    t("Release it on Waiting on you →")
                ),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;

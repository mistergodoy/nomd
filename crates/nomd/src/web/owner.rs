//! `/owner` (#554): the items that wait on the owner, each with its question
//! and a form to answer it (`Store::answer_owner`), and those the owner told
//! to wait (#664, an alternative that keeps the item waiting), each with a
//! form to release it, through the same path.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use nomd_core::{Choice, Error, Item, OwnerAnswer, Status, Store};

use super::Res;
use super::form::{done, hidden, post_form, refusal};
use super::i18n::{t, tf};
use super::layout::layout;
use super::pieces::{empty, esc, item_link, note};
use super::query::Params;

/// The item and the answer of the form of `/owner`: `choice` is a letter,
/// or `other` with `text` (what the owner wants instead); with a letter,
/// `text` is what they add. `release`: the go-ahead on an item the owner
/// told to wait (#664), with what they add in `text`, if anything.
pub(super) fn owner_answer(form: &Params) -> nomd_core::Result<(i64, OwnerAnswer)> {
    let id = form
        .number::<i64>("id")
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

/// `/owner` (#554): what waits on the owner, then what the owner told to wait
/// (#664). `answered`: the item just answered; `released`: the one just
/// released; `refused`: why the last answer was not taken.
pub(super) fn owner(store: &Store, q: &Params, refused: Option<&str>) -> Res {
    let waiting = store.awaiting_owner()?;
    let told = store.owner_waits()?;
    let mut c = said(store, q, refused);
    if waiting.is_empty() && told.is_empty() {
        c.push_str(&empty(t("Nothing waits on you.")));
    }
    for i in &waiting {
        c.push_str(&question_card(i));
    }
    if !told.is_empty() {
        let _ = write!(
            c,
            "<h2 id=\"told\">{}</h2>{}",
            t("Told to wait"),
            note(t(
                "Items you told to wait, out of the to-do list until you release them. \
                 Released, an item goes back to the to-do list, with what you add in its body."
            ))
        );
    }
    for i in &told {
        c.push_str(&told_card(i));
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

/// What the form just sent did, or why it was refused.
fn said(store: &Store, q: &Params, refused: Option<&str>) -> String {
    let mut c = String::new();
    if let Some(why) = refused {
        c.push_str(&refusal(t("The answer was not recorded:"), why));
    }
    if let Some(id) = q.number::<i64>("answered") {
        let link = item_link(id);
        // An alternative that keeps it waiting left it blocked (#595).
        let waits = store
            .get_item(id)
            .is_ok_and(|i| i.status == Status::Blocked);
        c.push_str(&done(&if waits {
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
        }));
    }
    if let Some(id) = q.number::<i64>("released") {
        c.push_str(&done(&tf(
            "Released: {} goes back to the to-do list, with your release in its body.",
            &[&item_link(id)],
        )));
    }
    c
}

/// An item that waits on the owner: its question, and a form with its
/// alternatives, "something else" and a text; sent, it is written through the
/// store (`post`).
fn question_card(i: &Item) -> String {
    let mut c = card_head(i);
    if let Some(by) = &i.claimed_by {
        c.push_str(&note(&tf("asked by {}", &[&esc(by)])));
    }
    c.push_str(&card_form(i.id));
    c.push_str("<fieldset>");
    for (n, ch) in i.choices.iter().enumerate() {
        c.push_str(&alternative(n, ch));
    }
    let _ = write!(
        c,
        "<label class=\"choice\"><input type=\"radio\" name=\"choice\" value=\"other\"> \
         <b>{}</b></label></fieldset>",
        t("Something else")
    );
    c.push_str(&card_end(
        t("What you add to it, or what you want instead"),
        t("Answer"),
    ));
    c
}

/// Alternative `n` of a question.
fn alternative(n: usize, ch: &Choice) -> String {
    let letter = Choice::letter(n);
    let mut c = format!(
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
    c
}

/// An item the owner told to wait (#664): out of the to-do list, held by no
/// one, until released here.
fn told_card(i: &Item) -> String {
    [
        card_head(i),
        card_form(i.id),
        hidden("release", 1),
        card_end(
            t("What you add, for whoever takes it (optional)"),
            t("Release"),
        ),
    ]
    .concat()
}

/// The start of an item's card: its title, and what it waits on.
fn card_head(i: &Item) -> String {
    format!(
        "<article class=\"card owner\" id=\"i{}\"><h3>{} {}</h3><p class=\"question\">{}</p>",
        i.id,
        item_link(i.id),
        esc(&i.title),
        esc(i.blocked_reason.as_deref().unwrap_or(""))
    )
}

/// The start of the form of item `id`'s card.
fn card_form(id: i64) -> String {
    post_form("/owner", "answer") + &hidden("id", id)
}

/// The end of a card and of its form: the owner's words, and the button that
/// sends them.
fn card_end(hint: &str, send: &str) -> String {
    format!(
        "<textarea name=\"text\" rows=\"2\" placeholder=\"{hint}\" aria-label=\"{}\"></textarea>\
         <button type=\"submit\">{send}</button></form></article>",
        t("Your answer")
    )
}

/// A link to the card of item `id` on `/owner`.
pub(super) fn owner_link(id: i64, label: &str) -> String {
    format!("<a href=\"/owner#i{id}\">{label}</a>")
}

/// The link to where item `i` is released, if the owner told it to wait
/// (#664).
pub(super) fn release_link(i: &Item) -> Option<String> {
    i.waits_for_owner_release()
        .then(|| owner_link(i.id, t("Release it on Waiting on you →")))
}

/// Of `items`, those the owner told to wait (#664), by id, each with its
/// [`release_link`]: it goes under the item in the lists of what waits on
/// something outside.
pub(super) fn release_links(items: &[&Item]) -> BTreeMap<i64, String> {
    items
        .iter()
        .filter_map(|i| Some((i.id, release_link(i)?)))
        .collect()
}

#[cfg(test)]
mod tests;

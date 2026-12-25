//! The edit form of an item's page (#667), and the change it makes.
//!
//! `/item/N` (#667): what the CLI's `update`, `status`, `link`, `unlink`
//! and `release` do to one item, chosen from the commands for what a
//! person does by hand: its fields (title, body, kind, priority, parent,
//! due date and period, permanent, topics, files: [`edit_patch`]); its
//! status, with the moves that fit the one it is in ([`status_forms`](super::item_status::status_forms):
//! unblock, back to the to-do list, block with what it waits on, close as
//! done, approve or return work in review, reopen, discard); its links;
//! and the claim of a session that left it. What only an agent does
//! (start, submit for review, ask the owner, create with the judge) stays
//! out. A form carries what it was made from: the status it saw, the
//! holder of the claim, a fingerprint of each field (of what it shows,
//! and of what it holds: a file with a secret is shown masked, #498, and
//! a form refused shows what was typed masked too). A change to what
//! someone else changed since the page was loaded is refused and says
//! what; the fields the owner did not touch are not written, so an
//! agent's change to them stays. The item is read, checked against the
//! form and written in one transaction (`Store::atomically`), so no
//! other writer lands between the check and the write; only the moves
//! the page offers from the status the item is in then are taken (the
//! go-ahead on what the owner told to wait stays `/owner`'s), and only
//! the claim of the holder the page showed, exactly, is let go.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use nomd_core::{Error, ItemDetail, ItemPatch, Kind, RefKind, Store, secrets};

use super::Res;
use super::form::{
    Refused, fingerprint, form_text, left_mask_input, line_set, refuse_left_mask, was, was_parts,
};
use super::i18n::t;
use super::item::item_form;
use super::layout::{checked, esc, kind_label};
use super::query::Query;

/// The fields of an item's edit form (#667), in its order, each carried
/// as the text [`item_fields`] makes of it.
const FIELDS: &[&str] = &[
    "title",
    "kind",
    "priority",
    "parent",
    "due",
    "every",
    "permanent",
    "tags",
    "files",
    "body",
];

/// Item `d`'s fields as its edit form carries them (#667), a text each:
/// what the page puts in the form, and what a form sent is compared with.
/// Topics and files are sets, one per line; a file with a secret comes
/// masked (#498), as the page shows it ([`edit_patch`] takes off the file
/// a masked line stands for).
fn item_fields(d: &ItemDetail) -> BTreeMap<&'static str, String> {
    let i = &d.item;
    let num = |n: Option<i64>| n.map(|n| n.to_string()).unwrap_or_default();
    let files: Vec<Cow<str>> = d
        .refs
        .iter()
        .filter(|(k, _)| *k == RefKind::File)
        .map(|(_, v)| secrets::mask(v))
        .collect();
    BTreeMap::from([
        ("title", form_text(&i.title)),
        ("kind", i.kind.as_str().to_owned()),
        ("priority", i.priority.to_string()),
        ("parent", num(i.parent_id)),
        ("due", i.due.clone().unwrap_or_default()),
        ("every", num(i.every)),
        ("permanent", if i.permanent { "1" } else { "" }.to_owned()),
        ("tags", line_set(d.tags.iter().map(String::as_str))),
        ("files", line_set(files.iter().map(AsRef::as_ref))),
        ("body", form_text(i.body.as_deref().unwrap_or_default())),
    ])
}

/// Item `d`'s fields as it holds them (#498): [`item_fields`] with the
/// files as they are, not masked, to tell what someone else changed since
/// a form was made: another value under the same mask is a change.
fn held_fields(d: &ItemDetail) -> BTreeMap<&'static str, String> {
    let mut held = item_fields(d);
    let files = d.refs.iter().filter(|(k, _)| *k == RefKind::File);
    held.insert("files", line_set(files.map(|(_, v)| v.as_str())));
    held
}

/// What an edit form sent (`value`, of `field`), masked as the page shows
/// what the item holds (#498), for the form to show it again after a
/// refusal: a file with a secret typed there is not written back into the
/// page, nor is a secret in the text the store refused for it. The files
/// are given as they were typed, in their order: a secret may take many
/// lines (a private key), so they are masked together, then line by line, as
/// [`item_fields`] masks each. Those the form shows anyway (`shown`) stay:
/// a key left without its end would take them with it.
fn masked_typed(field: &str, value: &str, shown: &str) -> String {
    if field != "files" {
        return secrets::mask(value).into_owned();
    }
    let known: BTreeSet<&str> = shown.lines().collect();
    let (kept, typed): (Vec<&str>, Vec<&str>) = value
        .lines()
        .map(str::trim)
        .partition(|l| known.contains(l));
    let typed = typed.join("\n");
    let typed = secrets::mask(&typed);
    let lines: Vec<Cow<str>> = typed.lines().map(secrets::mask).collect();
    line_set(kept.into_iter().chain(lines.iter().map(AsRef::as_ref)))
}

/// The fields an edit form sent (#667), as [`item_fields`] makes them:
/// only those it carries, each with its `was_` fingerprint. A box left
/// unchecked is not sent, so the fingerprint says the field was in the
/// form; a field left out of it is never cleared.
fn sent_fields(form: &Query) -> BTreeMap<&'static str, String> {
    let text = |k: &str| form_text(form.get(k).unwrap_or_default());
    FIELDS
        .iter()
        .filter(|f| form.get(&format!("was_{f}")).is_some())
        .map(|&f| {
            let v = match f {
                "parent" => text(f).trim_start_matches('#').to_owned(),
                "every" => Some(text(f)).filter(|e| e != "0").unwrap_or_default(),
                "permanent" => if form.flag(f) { "1" } else { "" }.to_owned(),
                "tags" => line_set(form.all("tag")),
                "files" => line_set(text(f).lines()),
                _ => text(f),
            };
            (f, v)
        })
        .collect()
}

/// What item `d`'s edit form changes (#667), as one patch
/// ([`Store::update_item`], one write): each field the owner changed in
/// the form (its text no longer the one its fingerprint was made from),
/// unless it is already so. A field someone else changed since the page
/// was made is refused, named: what the owner typed would be written over
/// it unseen; so is Reviewed when the due date or its period changed
/// since. The fields the owner did not touch are left out, so a change an
/// agent made to them stays. A file with a secret is a masked line in the
/// form (#498): taken off, it takes off the file; a value of it someone
/// else changed since, under the same mask, is a change as any other. `d`
/// is the item as the write finds it, read in its transaction
/// ([`Store::atomically`]).
pub(super) fn edit_patch(d: &ItemDetail, form: &Query) -> nomd_core::Result<ItemPatch> {
    let now = item_fields(d);
    let held = held_fields(d);
    let mut patch = ItemPatch {
        reviewed: form.flag("reviewed"),
        ..ItemPatch::default()
    };
    let mut changed_since = Vec::new();
    for (field, value) in sent_fields(form) {
        let (was_shown, was_held) =
            was_parts(form.get(&format!("was_{field}")).unwrap_or_default());
        let current = now.get(field).map(String::as_str).unwrap_or_default();
        if fingerprint(&value) == was_shown || value == current {
            continue;
        }
        let holds = held.get(field).map(String::as_str).unwrap_or_default();
        if fingerprint(holds) != was_held {
            changed_since.push(field);
            continue;
        }
        if field != "files" {
            refuse_left_mask(field, &value, form)?;
        }
        let number = |what: &str| -> nomd_core::Result<Option<i64>> {
            if value.is_empty() {
                return Ok(None);
            }
            value
                .parse()
                .map(Some)
                .map_err(|_| Error::Invalid(format!("{what} is a number, not {value:?}")))
        };
        // What leaves the set and what comes in: removals first.
        let set_change = || {
            let (old, new): (BTreeSet<&str>, BTreeSet<&str>) =
                (current.lines().collect(), value.lines().collect());
            let gone = old.difference(&new).map(|s| (*s).to_owned()).collect();
            let added = new.difference(&old).map(|s| (*s).to_owned()).collect();
            (gone, added)
        };
        match field {
            "title" => patch.title = Some(value.clone()),
            "kind" => patch.kind = Some(value.parse()?),
            "priority" => {
                patch.priority = Some(value.parse().map_err(|_| {
                    Error::Invalid(format!("the priority is 0 to 4, not {value:?}"))
                })?);
            }
            "parent" => patch.parent_id = Some(number("the parent")?),
            "due" => patch.due = Some(Some(value.clone()).filter(|v| !v.is_empty())),
            "every" => patch.every = Some(number("the period")?),
            "permanent" => patch.permanent = Some(value == "1"),
            "tags" => (patch.remove_tags, patch.add_tags) = set_change(),
            "files" => {
                let (gone, added): (Vec<String>, Vec<String>) = set_change();
                // A masked line that is no file of the item's (one typed
                // with a secret, shown masked after a refusal) would be
                // written as the mask: the file is typed again instead.
                if let Some(line) = added.iter().find(|f| f.contains(secrets::MASK_PREFIX)) {
                    return Err(Error::Invalid(format!(
                        "the file {line:?} is masked, and #{} has no file under that mask now: \
                         type the file again, or take the line off",
                        d.item.id
                    )));
                }
                // A line taken off is a file's as the form shows it, masked
                // if it has a secret (#498): what goes is the file.
                patch.remove_refs = d
                    .refs
                    .iter()
                    .filter(|(k, v)| {
                        *k == RefKind::File && gone.iter().any(|g| *g == secrets::mask(v))
                    })
                    .cloned()
                    .collect();
                patch.add_refs = added.into_iter().map(|f| (RefKind::File, f)).collect();
            }
            _ => patch.body = Some(Some(value.clone()).filter(|v| !v.is_empty())),
        }
    }
    // Reviewed moves the due date the item has by its period: from the
    // date and the period the page showed, or it would move on a date
    // someone else set (or moved on, reviewing it) since.
    if patch.reviewed {
        for field in ["due", "every"] {
            let Some(was) = form.get(&format!("was_{field}")) else {
                return Err(Error::Invalid(format!(
                    "the form does not say what {field} it saw: reload the page and send it again"
                )));
            };
            let holds = held.get(field).map(String::as_str).unwrap_or_default();
            if fingerprint(holds) != was_parts(was).1 && !changed_since.contains(&field) {
                changed_since.push(field);
            }
        }
    }
    if !changed_since.is_empty() {
        return Err(Error::Invalid(format!(
            "someone changed the {} of #{} since this page was loaded (an agent, or another \
             tab): it is shown as it is now, and what you typed is still in the form; send it \
             again to write yours over it",
            changed_since.join(", "),
            d.item.id
        )));
    }
    Ok(patch)
}

/// Item `d`'s edit form (#667): its fields, each with what it is now
/// ([`was`]). After a refused edit (`refused`), the fields the owner
/// changed come back as they typed them, masked (#498), the rest as they
/// are now: sent again, the form writes theirs over what changed in
/// between, and leaves the others.
pub(super) fn edit_form(store: &Store, d: &ItemDetail, refused: Option<&Refused>) -> Res {
    let i = &d.item;
    let now = item_fields(d);
    let held = held_fields(d);
    let typed = refused
        .map(|r| r.form)
        .filter(|f| f.get("do") == Some("edit"));
    let mut shown = now.clone();
    let mut left_masks = String::new();
    if let Some(form) = typed {
        for (field, value) in sent_fields(form) {
            let was = form.get(&format!("was_{field}")).unwrap_or_default();
            if fingerprint(&value) != was_parts(was).0 {
                // The files as typed: `value` has them sorted, which takes
                // a private key apart.
                let typed = match field {
                    "files" => form.get(field).unwrap_or_default(),
                    _ => &value,
                };
                let masked = masked_typed(field, typed, &now[field]);
                if field != "files" {
                    left_masks.push_str(&left_mask_input(field, &value, &masked, form));
                }
                shown.insert(field, masked);
            }
        }
    }
    let v = |f: &str| esc(shown.get(f).map(String::as_str).unwrap_or_default());
    let mut c = item_form(i.id, "edit", "edit");
    c.push_str(&left_masks);
    for f in FIELDS {
        let text = |m: &BTreeMap<&str, String>| m.get(f).cloned().unwrap_or_default();
        let _ = write!(
            c,
            "<input type=\"hidden\" name=\"was_{f}\" value=\"{}\">",
            was(&text(&now), &text(&held))
        );
    }
    let _ = write!(
        c,
        "<label class=\"wide\">{} <input name=\"title\" required value=\"{}\"></label>\
         <label>{} <select name=\"kind\">",
        t("Title"),
        v("title"),
        t("Kind")
    );
    let selected = |on: bool| if on { " selected" } else { "" };
    for k in Kind::ALL {
        let _ = write!(
            c,
            "<option value=\"{k}\"{}>{}</option>",
            selected(shown["kind"] == k.as_str()),
            kind_label(*k)
        );
    }
    let _ = write!(
        c,
        "</select></label><label>{} <select name=\"priority\">",
        t("Priority")
    );
    for p in 0..=4u8 {
        let _ = write!(
            c,
            "<option value=\"{p}\"{}>P{p}</option>",
            selected(shown["priority"] == p.to_string())
        );
    }
    let _ = write!(
        c,
        "</select></label>\
         <label>{} <input type=\"number\" name=\"parent\" min=\"1\" value=\"{}\"></label>\
         <label>{} <input type=\"date\" name=\"due\" value=\"{}\"></label>\
         <label>{} <input type=\"number\" name=\"every\" min=\"0\" value=\"{}\"></label>\
         <label><input type=\"checkbox\" name=\"permanent\" value=\"1\"{}> {}</label>",
        t("Parent"),
        v("parent"),
        t("Due"),
        v("due"),
        t("Every (days)"),
        v("every"),
        checked(shown["permanent"] == "1"),
        t("Permanent: kept if its branch is discarded")
    );
    if i.every.is_some() {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"reviewed\" value=\"1\"{}> {}</label>",
            checked(typed.is_some_and(|f| f.flag("reviewed"))),
            t("Reviewed: the due date moves on by its period")
        );
    }
    // The project's topics, and any tag of the item that is not one.
    let (_, topics) = store.list_topics()?;
    let on: BTreeSet<&str> = shown["tags"].lines().collect();
    let mut names: BTreeSet<&str> = topics.iter().map(|t| t.name.as_str()).collect();
    names.extend(d.tags.iter().map(String::as_str));
    let _ = write!(
        c,
        "<fieldset class=\"wide\"><legend>{}</legend>",
        t("Topics")
    );
    for name in names {
        let _ = write!(
            c,
            "<label class=\"tag\"><input type=\"checkbox\" name=\"tag\" value=\"{0}\"{1}> \
             {0}</label>",
            esc(name),
            checked(on.contains(name))
        );
    }
    let _ = write!(
        c,
        "</fieldset>\
         <label class=\"wide\">{} <textarea name=\"files\" rows=\"2\">\n{}</textarea></label>\
         <label class=\"wide\">{} <textarea name=\"body\" rows=\"14\">\n{}</textarea></label>\
         <button type=\"submit\">{}</button></form>",
        t("Files, one path per line"),
        v("files"),
        t("Body (Markdown)"),
        v("body"),
        t("Save")
    );
    Ok(c)
}

#[cfg(test)]
mod tests;

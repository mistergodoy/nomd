//! The edit form of an item's page (#667), and the change it makes: only the
//! fields the owner changed in it, each checked against what the form was
//! made from. The rules all the forms of the page follow are in `item`.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt::Write as _;

use nomd_core::{Error, ItemDetail, ItemPatch, Kind, RefKind, Store, secrets};

use super::Res;
use super::form::{
    Fields, Refused, box_value, fingerprint, form_text, item_form, left_mask_input, line_set,
    refuse_left_mask, text_area, was, was_input, was_parts,
};
use super::i18n::t;
use super::pieces::{checkbox, checked, esc, kind_label, options};
use super::query::Params;
use crate::changes::file_refs;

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
fn item_fields(d: &ItemDetail) -> Fields {
    let i = &d.item;
    let num = |n: Option<i64>| n.map(|n| n.to_string()).unwrap_or_default();
    let files: Vec<Cow<str>> = d
        .refs
        .iter()
        .filter(|(k, _)| *k == RefKind::File)
        .map(|(_, v)| secrets::mask(v))
        .collect();
    Fields::from([
        ("title", form_text(&i.title)),
        ("kind", i.kind.as_str().to_owned()),
        ("priority", i.priority.to_string()),
        ("parent", num(i.parent_id)),
        ("due", i.due.clone().unwrap_or_default()),
        ("every", num(i.every)),
        ("permanent", box_value(i.permanent)),
        ("tags", line_set(d.tags.iter().map(String::as_str))),
        ("files", line_set(files.iter().map(AsRef::as_ref))),
        ("body", form_text(i.body.as_deref().unwrap_or_default())),
    ])
}

/// Item `d`'s fields as it holds them (#498): [`item_fields`] with the
/// files as they are, not masked, to tell what someone else changed since
/// a form was made: another value under the same mask is a change.
fn held_fields(d: &ItemDetail) -> Fields {
    let mut held = item_fields(d);
    let files = d.refs.iter().filter(|(k, _)| *k == RefKind::File);
    held.insert("files", line_set(files.map(|(_, v)| v.as_str())));
    held
}

/// The files an edit form sent (`typed`), masked as the page shows those the
/// item has (#498), for the form to show them again after a refusal: one with
/// a secret typed there is not written back into the page. They come as they
/// were typed, in their order: a secret may take many lines (a private key),
/// so they are masked together, then line by line, as [`item_fields`] masks
/// each. Those the form shows anyway (`shown`) stay: a key left without its
/// end would take them with it.
fn masked_files(typed: &str, shown: &str) -> String {
    let known: BTreeSet<&str> = shown.lines().collect();
    let (kept, typed): (Vec<&str>, Vec<&str>) = typed
        .lines()
        .map(str::trim)
        .partition(|l| known.contains(l));
    let typed = typed.join("\n");
    let typed = secrets::mask(&typed);
    let lines: Vec<Cow<str>> = typed.lines().map(secrets::mask).collect();
    line_set(kept.into_iter().chain(lines.iter().map(AsRef::as_ref)))
}

/// The fields of an item its edit form changed (#667), as [`item_fields`]
/// makes them: those whose text is no longer the one the form showed, by the
/// `was_` beside each. A box left unchecked is not sent, so its `was_` says it
/// was in the form; a field left out of the form is never cleared.
fn item_typed(form: &Params) -> Fields {
    let text = |k: &str| form_text(form.get(k).unwrap_or_default());
    FIELDS
        .iter()
        .filter_map(|&f| {
            let (shown, _) = was_parts(form.was(f)?);
            let value = match f {
                "parent" => text(f).trim_start_matches('#').to_owned(),
                "every" => Some(text(f)).filter(|e| e != "0").unwrap_or_default(),
                "permanent" => box_value(form.flag(f)),
                "tags" => line_set(form.all("tag")),
                "files" => line_set(text(f).lines()),
                _ => text(f),
            };
            (fingerprint(&value) != shown).then_some((f, value))
        })
        .collect()
}

/// Whether what the item holds in `field` (`held`) is no longer what the form
/// was made from.
fn changed_since(field: &str, held: &Fields, form: &Params) -> bool {
    let (_, was_held) = was_parts(form.was(field).unwrap_or_default());
    fingerprint(&held[field]) != was_held
}

/// What item `d`'s edit form changes (#667), as one patch
/// ([`Store::update_item`], one write): each field the owner changed in the
/// form ([`item_typed`]), unless it is already so. A field someone else
/// changed since the page was made is refused, named: what the owner typed
/// would be written over it unseen; so is Reviewed when the due date or its
/// period changed since. The fields the owner did not touch are left out, so a
/// change an agent made to them stays. A file with a secret is a masked line
/// in the form (#498): taken off, it takes off the file; a value of it someone
/// else changed since, under the same mask, is a change as any other. `d` is
/// the item as the write finds it, read in its transaction
/// ([`Store::atomically`]).
pub(super) fn edit_patch(d: &ItemDetail, form: &Params) -> nomd_core::Result<ItemPatch> {
    let now = item_fields(d);
    let held = held_fields(d);
    let mut patch = ItemPatch {
        reviewed: form.flag("reviewed"),
        ..ItemPatch::default()
    };
    let mut changed = Vec::new();
    for (field, value) in item_typed(form) {
        if value == now[field] {
            continue;
        }
        if changed_since(field, &held, form) {
            changed.push(field);
            continue;
        }
        if field != "files" {
            refuse_left_mask(field, &value, form)?;
        }
        change(&mut patch, d, field, &now[field], value)?;
    }
    // Reviewed moves the due date the item has by its period: from the
    // date and the period the page showed, or it would move on a date
    // someone else set (or moved on, reviewing it) since.
    if patch.reviewed {
        for field in ["due", "every"] {
            if form.was(field).is_none() {
                return Err(Error::Invalid(format!(
                    "the form does not say what {field} it saw: reload the page and send it again"
                )));
            }
            if changed_since(field, &held, form) && !changed.contains(&field) {
                changed.push(field);
            }
        }
    }
    if !changed.is_empty() {
        return Err(Error::Invalid(format!(
            "someone changed the {} of #{} since this page was loaded (an agent, or another \
             tab): it is shown as it is now, and what you typed is still in the form; send it \
             again to write yours over it",
            changed.join(", "),
            d.item.id
        )));
    }
    Ok(patch)
}

/// Puts in `patch` the `field` of item `d` the owner changed, from what the
/// form shows of it now (`shown`) to `value`.
fn change(
    patch: &mut ItemPatch,
    d: &ItemDetail,
    field: &str,
    shown: &str,
    value: String,
) -> nomd_core::Result<()> {
    let number = |what: &str| -> nomd_core::Result<Option<i64>> {
        if value.is_empty() {
            return Ok(None);
        }
        value
            .parse()
            .map(Some)
            .map_err(|_| Error::Invalid(format!("{what} is a number, not {value:?}")))
    };
    match field {
        "title" => patch.title = Some(value),
        "kind" => patch.kind = Some(value.parse()?),
        "priority" => {
            patch.priority =
                Some(value.parse().map_err(|_| {
                    Error::Invalid(format!("the priority is 0 to 4, not {value:?}"))
                })?);
        }
        "parent" => patch.parent_id = Some(number("the parent")?),
        "due" => patch.due = Some(Some(value).filter(|v| !v.is_empty())),
        "every" => patch.every = Some(number("the period")?),
        "permanent" => patch.permanent = Some(value == "1"),
        "tags" => (patch.remove_tags, patch.add_tags) = lines_changed(shown, &value),
        "files" => change_files(patch, d, shown, &value)?,
        _ => patch.body = Some(Some(value).filter(|v| !v.is_empty())),
    }
    Ok(())
}

/// The lines that leave a set, then those that come into it, from `old` to
/// `new`.
fn lines_changed(old: &str, new: &str) -> (Vec<String>, Vec<String>) {
    let (old, new): (BTreeSet<&str>, BTreeSet<&str>) =
        (old.lines().collect(), new.lines().collect());
    let only =
        |a: &BTreeSet<&str>, b: &BTreeSet<&str>| a.difference(b).map(|s| (*s).to_owned()).collect();
    (only(&old, &new), only(&new, &old))
}

/// The files of item `d` the owner took off and put in, from `shown` to
/// `value`.
fn change_files(
    patch: &mut ItemPatch,
    d: &ItemDetail,
    shown: &str,
    value: &str,
) -> nomd_core::Result<()> {
    let (gone, added) = lines_changed(shown, value);
    // A masked line that is no file of the item's (one typed with a secret,
    // shown masked after a refusal) would be written as the mask: the file is
    // typed again instead.
    if let Some(line) = added.iter().find(|f| f.contains(secrets::MASK_PREFIX)) {
        return Err(Error::Invalid(format!(
            "the file {line:?} is masked, and #{} has no file under that mask now: \
             type the file again, or take the line off",
            d.item.id
        )));
    }
    // A line taken off is a file's as the form shows it, masked if it has a
    // secret (#498): what goes is the file.
    patch.remove_refs = d
        .refs
        .iter()
        .filter(|(k, v)| *k == RefKind::File && gone.iter().any(|g| *g == secrets::mask(v)))
        .cloned()
        .collect();
    patch.add_refs = file_refs(added);
    Ok(())
}

/// Item `d`'s edit form (#667): its fields, each with what it is now
/// ([`was`]). After a refused edit (`refused`), the fields the owner
/// changed come back as they typed them, masked (#498), the rest as they
/// are now: sent again, the form writes theirs over what changed in
/// between, and leaves the others.
pub(super) fn edit_form(store: &Store, d: &ItemDetail, refused: Option<&Refused>) -> Res {
    let now = item_fields(d);
    let held = held_fields(d);
    let typed = refused
        .map(|r| r.form)
        .filter(|f| f.get("do") == Some("edit"));
    let mut shown = now.clone();
    let mut c = item_form(d.item.id, "edit", "edit");
    if let Some(form) = typed {
        c.push_str(&typed_again(form, &mut shown));
    }
    for f in FIELDS {
        c.push_str(&was_input(f, &was(&now[f], &held[f])));
    }
    let _ = write!(
        c,
        "<label class=\"wide\">{} <input name=\"title\" required value=\"{}\"></label>\
         <label>{} <select name=\"kind\">{}</select></label>\
         <label>{} <select name=\"priority\">{}</select></label>\
         <label>{} <input type=\"number\" name=\"parent\" min=\"1\" value=\"{}\"></label>\
         <label>{} <input type=\"date\" name=\"due\" value=\"{}\"></label>\
         <label>{} <input type=\"number\" name=\"every\" min=\"0\" value=\"{}\"></label>{}",
        t("Title"),
        esc(&shown["title"]),
        t("Kind"),
        options(
            Some(&shown["kind"]),
            Kind::ALL.iter().map(|k| (k.as_str(), kind_label(*k)))
        ),
        t("Priority"),
        options(
            Some(&shown["priority"]),
            (0..=4u8).map(|p| (p.to_string(), format!("P{p}")))
        ),
        t("Parent"),
        esc(&shown["parent"]),
        t("Due"),
        esc(&shown["due"]),
        t("Every (days)"),
        esc(&shown["every"]),
        checkbox(
            "permanent",
            1,
            shown["permanent"] == "1",
            t("Permanent: kept if its branch is discarded")
        )
    );
    if d.item.every.is_some() {
        c.push_str(&checkbox(
            "reviewed",
            1,
            typed.is_some_and(|f| f.flag("reviewed")),
            t("Reviewed: the due date moves on by its period"),
        ));
    }
    c.push_str(&topic_boxes(store, d, &shown["tags"])?);
    let _ = write!(
        c,
        "{}{}<button type=\"submit\">{}</button></form>",
        text_area("files", t("Files, one path per line"), 2, &shown["files"]),
        text_area("body", t("Body (Markdown)"), 14, &shown["body"]),
        t("Save")
    );
    Ok(c)
}

/// Puts back in `shown`, the fields as the item has them, what the owner typed
/// in the edit form just refused, masked, and returns what the form carries
/// for the masks left in it ([`left_mask_input`]). The files have a check of
/// their own ([`change_files`]).
fn typed_again(form: &Params, shown: &mut Fields) -> String {
    let mut left_masks = String::new();
    for (field, value) in item_typed(form) {
        let masked = if field == "files" {
            // As typed: `value` has them sorted, which takes a private key
            // apart.
            masked_files(form.get(field).unwrap_or_default(), &shown[field])
        } else {
            let masked = secrets::mask(&value).into_owned();
            left_masks.push_str(&left_mask_input(field, &value, &masked, form));
            masked
        };
        shown.insert(field, masked);
    }
    left_masks
}

/// The boxes of the project's topics, and of any tag of item `d` that is not
/// one; `on`: those checked, one per line.
fn topic_boxes(store: &Store, d: &ItemDetail, on: &str) -> Res {
    let (_, topics) = store.list_topics()?;
    let on: BTreeSet<&str> = on.lines().collect();
    let mut names: BTreeSet<&str> = topics.iter().map(|topic| topic.name.as_str()).collect();
    names.extend(d.tags.iter().map(String::as_str));
    let mut c = format!("<fieldset class=\"wide\"><legend>{}</legend>", t("Topics"));
    for name in names {
        let _ = write!(
            c,
            "<label class=\"tag\"><input type=\"checkbox\" name=\"tag\" value=\"{0}\"{1}> \
             {0}</label>",
            esc(name),
            checked(on.contains(name))
        );
    }
    c.push_str("</fieldset>");
    Ok(c)
}

#[cfg(test)]
mod tests;

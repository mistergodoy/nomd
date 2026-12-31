//! `/item/N`: the whole item, with its links and the forms that change it.
//!
//! The forms (#667) do to one item what the CLI's `update`, `status`,
//! `link`, `unlink`, `archive` and `release` do, chosen from the commands for
//! what a person does by hand: its fields (title, body, kind, priority, parent,
//! due date and period, permanent, topics, files: [`edit_patch`]); its status,
//! with the moves that fit the one it is in ([`status_forms`]: unblock, back
//! to the to-do list, block with what it waits on, close as done, approve or
//! return work in review, reopen, discard); its links; the archive, for a
//! closed one; and the claim of a session that left it. What only an agent
//! does (start, submit for review, ask the owner, create with the judge) stays
//! out.
//!
//! A form carries what it was made from: the status it saw, the holder of the
//! claim, a fingerprint of each field (of what it shows, and of what it holds:
//! a file with a secret is shown masked, #498, and the edit form, refused,
//! shows what was typed masked too). A change to what someone else changed
//! since the page was loaded is refused and says what; the fields the owner
//! did not touch are not written, so an agent's change to them stays.
//!
//! The item is read, checked against the form and written in one
//! transaction (`Store::atomically`), so no other writer lands between the
//! check and the write; only the moves the page offers from the status the
//! item is in then are taken (the go-ahead on what the owner told to wait
//! stays `/owner`'s), and only the claim of the holder the page showed,
//! exactly, is let go.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::PathBuf;

use nomd_core::{
    Error, Item, ItemDetail, Kind, LinkInfo, LinkKind, RefKind, Status, Store, render, secrets,
};

use super::Res;
use super::form::{Refused, done, hidden, item_form, refusal};
use super::history::event_table;
use super::i18n::{t, tf};
use super::item_edit::{edit_form, edit_patch};
use super::item_status::{as_seen, status_change, status_forms};
use super::items::{item_table, progress_text};
use super::layout::layout;
use super::markdown::markdown;
use super::owner::{owner_link, release_link};
use super::pieces::{
    due_text, empty, esc, fact, item_link, item_links, kind_badge, link_verb, note, reference,
    section_head, status_badge, tag_link,
};
use super::query::{Params, encode};

/// The page of item `id`, its pieces in the order they are read.
pub(super) fn item(store: &Store, id: i64, q: &Params, refused: Option<&Refused>) -> Res {
    let d = store.show(id)?;
    let i = &d.item;
    let body = match &i.body {
        Some(b) => format!("<div class=\"md\">{}</div>", markdown(b)),
        None => empty(t("No body.")),
    };
    let ended = resolution(i);
    let images = loose_images(&d.refs, &[&body, &ended]);
    let c = [
        said(store, i, q, refused)?,
        badges(&d),
        facts(store, i),
        change_section(store, &d, refused)?,
        body,
        ended,
        images,
        references(&d.refs),
        links(&d),
        children(store, &d)?,
        section_head(t("History"), d.events.len()),
        event_table(&d.events, i.id, &d.returns),
        "</section>".to_owned(),
    ]
    .concat();
    Ok(layout(
        store,
        &format!("#{} {}", i.id, i.title),
        "item",
        "",
        &c,
    ))
}

/// What the form just sent did (#667), or why it was refused.
fn said(store: &Store, i: &Item, q: &Params, refused: Option<&Refused>) -> Res {
    let mut c = String::new();
    if let Some(r) = refused {
        c.push_str(&refusal(t("Not changed:"), &r.why));
    }
    let said = match q.get("done") {
        Some("edit") => Some(t("Saved.").to_owned()),
        Some("same") => Some(t("Nothing changed: the form had the item as it is.").to_owned()),
        Some("status") => Some(tf("Status changed: now {}.", &[&status_badge(i.status)])),
        Some("link") => Some(t("Link added.").to_owned()),
        Some("unlink") => Some(t("Link removed.").to_owned()),
        Some("archive") => {
            Some(t("Archived: out of the lists; the search still finds it.").to_owned())
        }
        Some("unarchive") => Some(t("Taken out of the archive.").to_owned()),
        Some("release") => Some(t("Claim released: no one holds it.").to_owned()),
        _ => None,
    };
    if let Some(said) = said {
        c.push_str(&done(&said));
    }
    // What its discard let go of (#920), as the CLI and the MCP tools say.
    if q.get("done") == Some("status") && i.status == Status::Discarded {
        for (freed, blockers) in store.freed_by_discard(i.id)? {
            let blockers = item_links(&blockers);
            c.push_str(&note(&tf(
                "{} no longer waits on {}, as it did through this item. To keep that order, add \
                 a link on its page: blocked by {}.",
                &[&item_link(freed), &blockers, &blockers],
            )));
        }
    }
    // A new text that cites items with no link (#239), as the CLI and the
    // MCP tools say.
    let cited: Vec<i64> = q
        .get("cites")
        .unwrap_or_default()
        .split(',')
        .filter_map(|n| n.trim().parse().ok())
        .collect();
    if !cited.is_empty() {
        c.push_str(&note(&tf(
            "The new text cites {} with no link: link the ones it bears on, below.",
            &[&item_links(&cited)],
        )));
    }
    Ok(c)
}

/// Its kind, status and priority, what it is marked as, and its topics.
fn badges(d: &ItemDetail) -> String {
    let i = &d.item;
    let mut c = format!(
        "<div class=\"meta\">{} {} <span class=\"badge\">P{}</span>",
        kind_badge(i.kind),
        status_badge(i.status),
        i.priority
    );
    if i.archived {
        let _ = write!(c, " <span class=\"badge\">{}</span>", t("archived"));
    }
    if i.permanent {
        let _ = write!(c, " <span class=\"badge\">{}</span>", t("permanent"));
    }
    for tag in &d.tags {
        let _ = write!(c, " {}", tag_link(tag));
    }
    c.push_str("</div>");
    c
}

/// What holds it, what came back from its review, its parent, who has it,
/// and its dates.
fn facts(store: &Store, i: &Item) -> String {
    let time = |at: &str| esc(&render::time(at));
    let mut c = "<dl class=\"facts\">".to_owned();
    if let Some(reason) = &i.blocked_reason {
        c.push_str(&waits_on(i, reason));
    }
    if let Some(n) = &i.review_note {
        let label = if i.status == Status::Discarded {
            t("Why discarded")
        } else {
            t("Returned from review")
        };
        c.push_str(&fact(label, &esc(n)));
    }
    if let Some(due) = due_text(i) {
        c.push_str(&fact(t("Due"), &due));
    }
    if let Some(p) = i.parent_id {
        // As a link reads (#543), or the number alone if it cannot be read.
        let shown = store
            .get_item(p)
            .map(|p| linked_item(p.id, p.kind, &p.title))
            .unwrap_or_else(|_| format!("#{p}"));
        let link = format!("<a href=\"/item/{p}\">{}</a>", esc(&shown));
        c.push_str(&fact(t("Parent"), &link));
    }
    if let Some(holder) = &i.claimed_by {
        let since = i.claimed_at.as_deref().map(time).unwrap_or_default();
        c.push_str(&fact(t("Claimed by"), &format!("{} {since}", esc(holder))));
    }
    if let Some(b) = &i.origin_branch {
        c.push_str(&fact(t("Created on"), &esc(b)));
    }
    c.push_str(&fact(t("Created"), &time(&i.created_at)));
    c.push_str(&fact(t("Updated"), &time(&i.updated_at)));
    if let Some(at) = &i.closed_at {
        c.push_str(&fact(t("Closed"), &time(at)));
    }
    c.push_str("</dl>");
    c
}

/// The `reason` item `i` waits, as a fact: what it asks the owner, with the
/// alternatives and the link to answer it, or what it is blocked on.
fn waits_on(i: &Item, reason: &str) -> String {
    let mut c = esc(reason);
    if i.status == Status::AwaitingOwner {
        for (n, ch) in i.choices.iter().enumerate() {
            let _ = write!(c, "<br>{}", esc(&nomd_core::choice_line(n, ch)));
        }
        let _ = write!(c, "<br>{}", owner_link(i.id, t("Answer it →")));
        return fact(t("Asks the owner"), &c);
    }
    // Released where the owner's answers are (#664).
    if let Some(release) = release_link(i) {
        let _ = write!(c, "<br>{release}");
    }
    fact(t("Waiting on"), &c)
}

/// What the owner changes on the page (#667): its status and its claim, and
/// its fields, in a form shown open when it is the one just refused.
fn change_section(store: &Store, d: &ItemDetail, refused: Option<&Refused>) -> Res {
    let review = store.review_kinds()?.contains(&d.item.kind);
    let (buttons, forms) = status_forms(&d.item, review);
    let open = if refused.is_some_and(|r| r.form.get("do") == Some("edit")) {
        " open"
    } else {
        ""
    };
    Ok(format!(
        "<section class=\"actions\" id=\"change\"><div class=\"buttons\">{buttons}</div>{forms}\
         <details class=\"act\"{open}><summary>{}</summary>{}</details>{}</section>",
        t("Edit"),
        edit_form(store, d, refused)?,
        note(t(
            "Written as you, with no session, as the CLI writes: each change goes in the \
             history below."
        ))
    ))
}

/// What was done (#225), from the resolution given when it closed. A
/// discarded item that carries one was done (or submitted) and then
/// discarded, not reopened (#405); one that left the review without
/// being approved never ended (#619).
fn resolution(i: &Item) -> String {
    let Some(r) = &i.resolution else {
        return String::new();
    };
    let title = match i.status {
        Status::Done => t("How it ended"),
        Status::Review => t("Submitted for review"),
        Status::Discarded => t("What was done (before it was discarded)"),
        _ if i.unapproved => t("Submitted for review (not approved)"),
        _ => t("How it ended (before it was reopened)"),
    };
    format!(
        "<section><h2>{title}</h2><div class=\"md\">{}</div></section>",
        markdown(r)
    )
}

/// The attached images that `shown`, the HTML of its body and of its
/// resolution, does not have inline (#847: a link to one, or its Markdown in
/// code, does not show it); one whose name has a secret only among the
/// [`references`], masked (#498).
fn loose_images(refs: &[(RefKind, String)], shown: &[&str]) -> String {
    let inline = |name: &str| {
        let img = format!("<img src=\"/files/{}\"", esc(name));
        shown.iter().any(|html| html.contains(&img))
    };
    let loose: Vec<&String> = refs
        .iter()
        .filter(|(k, v)| {
            *k == RefKind::Image && !inline(v) && matches!(secrets::mask(v), Cow::Borrowed(_))
        })
        .map(|(_, v)| v)
        .collect();
    if loose.is_empty() {
        return String::new();
    }
    let mut c = format!("<section><h2>{}</h2>", t("Images"));
    for name in loose {
        let _ = write!(
            c,
            "<figure><a href=\"/files/{0}\"><img src=\"/files/{0}\" alt=\"{0}\"></a>\
             <figcaption><code>{0}</code></figcaption></figure>",
            esc(name)
        );
    }
    c.push_str("</section>");
    c
}

fn references(refs: &[(RefKind, String)]) -> String {
    if refs.is_empty() {
        return String::new();
    }
    let mut c = format!("<section><h2>{}</h2><ul>", t("References"));
    for (kind, value) in refs {
        let _ = write!(c, "<li>{}</li>", reference(*kind, value));
    }
    c.push_str("</ul></section>");
    c
}

/// Its links, and the form that adds one: there with no link too.
fn links(d: &ItemDetail) -> String {
    let id = d.item.id;
    let mut c = format!("<section><h2 id=\"links\">{}</h2>", t("Links"));
    if !d.links.is_empty() {
        c.push_str("<ul>");
        for l in &d.links {
            c.push_str(&link_row(id, l));
        }
        c.push_str("</ul>");
    }
    let _ = write!(
        c,
        "<details class=\"act\"><summary>{}</summary>{}<label>#{id} <select name=\"rel\">",
        t("Add a link"),
        item_form(id, "link", "act")
    );
    for (rel, kind, outgoing) in RELATIONS {
        let _ = write!(
            c,
            "<option value=\"{rel}\">{}</option>",
            link_verb(*kind, *outgoing)
        );
    }
    let _ = write!(
        c,
        "</select></label><label>{} <input type=\"number\" name=\"other\" min=\"1\" required>\
         </label><button type=\"submit\">{}</button></form></details></section>",
        t("item #"),
        t("Add")
    );
    c
}

/// A link of item `id`, with the button that removes it.
fn link_row(id: i64, l: &LinkInfo) -> String {
    let (src, dst) = if l.outgoing {
        (id, l.other_id)
    } else {
        (l.other_id, id)
    };
    let remove = t("Remove this link");
    format!(
        "<li>{} <a href=\"/item/{}\">{}</a> {} {}{}{}{}\
         <button type=\"submit\" class=\"quiet\" title=\"{remove}\" aria-label=\"{remove}\">\
         ×</button></form></li>",
        link_verb(l.kind, l.outgoing),
        l.other_id,
        esc(&linked_item(l.other_id, l.other_kind, &l.other_title)),
        status_badge(l.other_status),
        item_form(id, "unlink", "inline"),
        hidden("src", src),
        hidden("kind", l.kind.as_str()),
        hidden("dst", dst)
    )
}

/// A linked item as its link reads (#543): `#508 Note: title`, the kind
/// capitalized after the number. The text only: the caller escapes it.
fn linked_item(id: i64, kind: Kind, title: &str) -> String {
    let kind = match kind {
        Kind::Task => t("Task"),
        Kind::Bug => t("Bug"),
        Kind::Debt => t("Debt"),
        Kind::Decision => t("Decision"),
        Kind::Note => t("Note"),
    };
    format!("#{id} {kind}: {title}")
}

/// The links the form of an item's page adds (#667): the value it sends, and
/// the kind of the link, from this item (`true`: this blocks #N) or to it
/// (this is blocked by #N). Its label is how the page reads such a link
/// ([`link_verb`]).
const RELATIONS: &[(&str, LinkKind, bool)] = &[
    ("related", LinkKind::Related, true),
    ("blocks", LinkKind::Blocks, true),
    ("blocked_by", LinkKind::Blocks, false),
    ("supersedes", LinkKind::Supersedes, true),
    ("superseded_by", LinkKind::Supersedes, false),
    ("duplicates", LinkKind::Duplicates, true),
    ("duplicated_by", LinkKind::Duplicates, false),
];

/// The items under it, and how many of them are done (#905).
fn children(store: &Store, d: &ItemDetail) -> Res {
    if d.children.is_empty() {
        return Ok(String::new());
    }
    let done = d
        .progress()
        .map(|p| format!(" <span class=\"muted\">{}</span>", progress_text(p)))
        .unwrap_or_default();
    let tags = store.tags_by_item()?;
    let children: Vec<&Item> = d.children.iter().collect();
    Ok(format!(
        "<section><h2>{}{done}</h2>{}</section>",
        t("Children"),
        item_table(&children, &tags, false)
    ))
}

/// Writes what a form of item `id`'s page sent (#667) through `w`, the
/// store opened for it, and says what it did as the query of the page it
/// goes back to (`done=…`). Each is what the CLI's command does, through
/// the same call of the store: `update` ([`edit`]), `status`
/// ([`status_change`]), `link`, `unlink`, `archive` and `release`. Run inside
/// [`Store::atomically`]: what it reads to check the form against is what
/// it writes over, and a refusal anywhere writes nothing.
pub(super) fn item_change(w: &mut Store, id: i64, form: &Params) -> nomd_core::Result<String> {
    match form.get("do").unwrap_or_default() {
        "edit" => edit(w, id, form),
        "status" => status_change(w, id, form).map(|()| "done=status".to_owned()),
        "link" => add_link(w, id, form),
        "unlink" => remove_link(w, id, form),
        "archive" => {
            as_seen(&w.get_item(id)?, form)?;
            w.archive(id).map(|()| "done=archive".to_owned())
        }
        "unarchive" => w.unarchive(id).map(|()| "done=unarchive".to_owned()),
        "release" => release(w, id, form),
        what => Err(Error::Invalid(format!(
            "the form asks for {what:?}, which this page does not do"
        ))),
    }
}

/// The fields the owner changed ([`edit_patch`]).
fn edit(w: &mut Store, id: i64, form: &Params) -> nomd_core::Result<String> {
    let d = w.show(id)?;
    let mut patch = edit_patch(&d, form)?;
    // The files as the CLI records them (#722), from the root of the
    // worktree the page was started in.
    let root = w.actor().worktree.clone().map(PathBuf::from);
    if let Some(root) = root.or_else(|| std::env::current_dir().ok()) {
        w.place_files(id, &mut patch, &root, None)?;
    }
    let text = patch.title.is_some() || patch.body.is_some();
    if patch.is_empty() || !w.update_item(id, patch)? {
        return Ok("done=same".to_owned());
    }
    // What the new text cites with no link (#239).
    let cited = if text {
        w.unlinked_citations(id, &w.get_item(id)?.text(), &d.item.text())?
    } else {
        Vec::new()
    };
    if cited.is_empty() {
        return Ok("done=edit".to_owned());
    }
    let ids: Vec<String> = cited.iter().map(|i| i.id.to_string()).collect();
    Ok(format!("done=edit&cites={}", encode(&ids.join(","))))
}

fn add_link(w: &mut Store, id: i64, form: &Params) -> nomd_core::Result<String> {
    let other = item_number(form, "other")?;
    let rel = form.get("rel").unwrap_or_default();
    let Some((_, kind, outgoing)) = RELATIONS.iter().find(|(value, ..)| *value == rel) else {
        return Err(Error::Invalid(format!("no link {rel:?}")));
    };
    let (src, dst) = if *outgoing { (id, other) } else { (other, id) };
    w.link(src, *kind, dst)?;
    Ok("done=link#links".to_owned())
}

fn remove_link(w: &mut Store, id: i64, form: &Params) -> nomd_core::Result<String> {
    let (src, dst) = (item_number(form, "src")?, item_number(form, "dst")?);
    let kind: LinkKind = form.get("kind").unwrap_or_default().parse()?;
    if src != id && dst != id {
        return Err(Error::Invalid(format!(
            "the link {src} {kind} {dst} is not #{id}'s"
        )));
    }
    w.unlink(src, kind, dst)?;
    Ok("done=unlink#links".to_owned())
}

/// The claim the page showed, that holder's exactly: refused if another
/// holds it now, a subagent of the same session included.
fn release(w: &mut Store, id: i64, form: &Params) -> nomd_core::Result<String> {
    let Some(holder) = form.get("holder") else {
        return Err(Error::Invalid(
            "the form does not say whose claim it saw: reload the page and send it again".into(),
        ));
    };
    match w.get_item(id)?.claimed_by {
        Some(now) if now == holder => {}
        Some(now) => {
            return Err(Error::Invalid(format!(
                "#{id} is claimed by {now} now, not {holder} as this page showed it: \
                 it is shown as it is now"
            )));
        }
        None => return Err(Error::Invalid(format!("#{id} is not claimed now"))),
    }
    w.release(id, Some(holder))?;
    Ok("done=release".to_owned())
}

/// The number of an item the form gives in `key`.
fn item_number(form: &Params, key: &str) -> nomd_core::Result<i64> {
    form.item(key)
        .ok_or_else(|| Error::Invalid(format!("the form gives no item number in {key}")))
}

#[cfg(test)]
mod tests;

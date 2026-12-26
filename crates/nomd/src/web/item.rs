//! `/item/N`: the whole item, with its links and the forms that change it.
//!
//! The forms (#667) do to one item what the CLI's `update`, `status`,
//! `link`, `unlink` and `release` do, chosen from the commands for what a
//! person does by hand: its fields (title, body, kind, priority, parent, due
//! date and period, permanent, topics, files: [`edit_patch`]); its status,
//! with the moves that fit the one it is in ([`status_forms`]: unblock, back
//! to the to-do list, block with what it waits on, close as done, approve or
//! return work in review, reopen, discard); its links; and the claim of a
//! session that left it. What only an agent does (start, submit for review,
//! ask the owner, create with the judge) stays out.
//!
//! A form carries what it was made from: the status it saw, the holder of
//! the claim, a fingerprint of each field (of what it shows, and of what it
//! holds: a file with a secret is shown masked, #498, and a form refused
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

use nomd_core::{Error, Kind, LinkKind, RefKind, Status, Store, images, render, secrets};

use super::Res;
use super::form::{Refused, form_token};
use super::history::{event_table, masked_value};
use super::i18n::{t, tf};
use super::item_edit::{edit_form, edit_patch};
use super::item_status::{status_change, status_forms};
use super::items::item_table;
use super::layout::{due_text, esc, kind_badge, layout, status_badge, tag_link};
use super::markdown::markdown;
use super::query::{Params, encode};

pub(super) fn item(store: &Store, id: i64, q: &Params, refused: Option<&Refused>) -> Res {
    let d = store.show(id)?;
    let i = &d.item;
    let mut c = String::new();
    // What the form just sent did (#667), or why it was refused.
    if let Some(r) = refused {
        let _ = write!(
            c,
            "<p class=\"error\">{} {}</p>",
            t("Not changed:"),
            esc(&r.why)
        );
    }
    let said = match q.get("done") {
        Some("edit") => Some(t("Saved.").to_owned()),
        Some("same") => Some(t("Nothing changed: the form had the item as it is.").to_owned()),
        Some("status") => Some(tf("Status changed: now {}.", &[&status_badge(i.status)])),
        Some("link") => Some(t("Link added.").to_owned()),
        Some("unlink") => Some(t("Link removed.").to_owned()),
        Some("release") => Some(t("Claim released: no one holds it.").to_owned()),
        _ => None,
    };
    if let Some(said) = said {
        let _ = write!(c, "<p class=\"done\">{said}</p>");
    }
    // A new text that cites items with no link (#239), as the CLI and the
    // MCP tools say.
    let cited: Vec<String> = q
        .get("cites")
        .unwrap_or_default()
        .split(',')
        .filter_map(|n| n.trim().parse::<i64>().ok())
        .map(|n| format!("<a href=\"/item/{n}\">#{n}</a>"))
        .collect();
    if !cited.is_empty() {
        let _ = write!(
            c,
            "<p class=\"note\">{}</p>",
            tf(
                "The new text cites {} with no link: link the ones it bears on, below.",
                &[&cited.join(", ")]
            )
        );
    }
    c.push_str("<div class=\"meta\">");
    let _ = write!(
        c,
        "{} {} <span class=\"badge\">P{}</span>",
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
    c.push_str("</div><dl class=\"facts\">");
    if let Some(r) = &i.blocked_reason {
        if i.status == Status::AwaitingOwner {
            let mut asked = esc(r);
            for (n, ch) in i.choices.iter().enumerate() {
                let _ = write!(asked, "<br>{}", esc(&nomd_core::choice_line(n, ch)));
            }
            let _ = write!(
                asked,
                "<br><a href=\"/owner#i{}\">{}</a>",
                i.id,
                t("Answer it →")
            );
            let _ = write!(c, "<dt>{}</dt><dd>{asked}</dd>", t("Asks the owner"));
        } else {
            let mut waits = esc(r);
            // Released where the owner's answers are (#664).
            if i.waits_for_owner_release() {
                let _ = write!(
                    waits,
                    "<br><a href=\"/owner#i{}\">{}</a>",
                    i.id,
                    t("Release it on Waiting on you →")
                );
            }
            let _ = write!(c, "<dt>{}</dt><dd>{waits}</dd>", t("Waiting on"));
        }
    }
    if let Some(n) = &i.review_note {
        let _ = write!(
            c,
            "<dt>{}</dt><dd>{}</dd>",
            if i.status == Status::Discarded {
                t("Why discarded")
            } else {
                t("Returned from review")
            },
            esc(n)
        );
    }
    if let Some(due) = due_text(i) {
        let _ = write!(c, "<dt>{}</dt><dd>{due}</dd>", t("Due"));
    }
    if let Some(p) = i.parent_id {
        // As a link reads (#543), or the number alone if it cannot be read.
        let shown = store
            .get_item(p)
            .map(|p| linked_item(p.id, p.kind, &p.title))
            .unwrap_or_else(|_| format!("#{p}"));
        let _ = write!(
            c,
            "<dt>{}</dt><dd><a href=\"/item/{p}\">{}</a></dd>",
            t("Parent"),
            esc(&shown)
        );
    }
    if let Some(cl) = &i.claimed_by {
        let since = i
            .claimed_at
            .as_deref()
            .map(render::time)
            .unwrap_or_default();
        let _ = write!(
            c,
            "<dt>{}</dt><dd>{} {}</dd>",
            t("Claimed by"),
            esc(cl),
            esc(&since)
        );
    }
    if let Some(b) = &i.origin_branch {
        let _ = write!(c, "<dt>{}</dt><dd>{}</dd>", t("Created on"), esc(b));
    }
    let _ = write!(
        c,
        "<dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd>",
        t("Created"),
        esc(&render::time(&i.created_at)),
        t("Updated"),
        esc(&render::time(&i.updated_at))
    );
    if let Some(cl) = &i.closed_at {
        let _ = write!(
            c,
            "<dt>{}</dt><dd>{}</dd>",
            t("Closed"),
            esc(&render::time(cl))
        );
    }
    c.push_str("</dl>");

    // What the owner changes on the page (#667).
    let review = store.review_kinds()?.contains(&i.kind);
    let (buttons, forms) = status_forms(i, review);
    let _ = write!(
        c,
        "<section class=\"actions\" id=\"change\"><div class=\"buttons\">{buttons}</div>{forms}\
         <details class=\"act\"{}><summary>{}</summary>{}</details>\
         <p class=\"note\">{}</p></section>",
        if refused.is_some_and(|r| r.form.get("do") == Some("edit")) {
            " open"
        } else {
            ""
        },
        t("Edit"),
        edit_form(store, &d, refused)?,
        t(
            "Written as you, with no session, as the CLI writes: each change goes in the \
             history below."
        )
    );

    match &i.body {
        Some(b) => {
            let _ = write!(c, "<div class=\"md\">{}</div>", markdown(b));
        }
        None => {
            let _ = write!(c, "<p class=\"empty\">{}</p>", t("No body."));
        }
    }
    // What was done (#225), from the resolution given when it closed. A
    // discarded item that carries one was done (or submitted) and then
    // discarded, not reopened (#405); one that left the review without
    // being approved never ended (#619).
    if let Some(r) = &i.resolution {
        let title = match i.status {
            Status::Done => t("How it ended"),
            Status::Review => t("Submitted for review"),
            Status::Discarded => t("What was done (before it was discarded)"),
            _ if i.unapproved => t("Submitted for review (not approved)"),
            _ => t("How it ended (before it was reopened)"),
        };
        let _ = write!(
            c,
            "<section><h2>{title}</h2><div class=\"md\">{}</div></section>",
            markdown(r)
        );
    }

    // Images the body does not show inline, below it; one whose name has a
    // secret only among the references, masked (#498).
    let body = i.body.as_deref().unwrap_or("");
    let loose: Vec<&String> = d
        .refs
        .iter()
        .filter(|(k, v)| {
            *k == RefKind::Image
                && !body.contains(&format!("]({v})"))
                && matches!(secrets::mask(v), Cow::Borrowed(_))
        })
        .map(|(_, v)| v)
        .collect();
    if !loose.is_empty() {
        let _ = write!(c, "<section><h2>{}</h2>", t("Images"));
        for name in loose {
            let _ = write!(
                c,
                "<figure><a href=\"/files/{0}\"><img src=\"/files/{0}\" alt=\"{0}\"></a>\
                 <figcaption><code>{0}</code></figcaption></figure>",
                esc(name)
            );
        }
        c.push_str("</section>");
    }

    if !d.refs.is_empty() {
        let _ = write!(c, "<section><h2>{}</h2><ul>", t("References"));
        for (kind, value) in &d.refs {
            let _ = write!(c, "<li>{}</li>", reference(*kind, value));
        }
        c.push_str("</ul></section>");
    }

    let _ = write!(c, "<section><h2 id=\"links\">{}</h2>", t("Links"));
    if !d.links.is_empty() {
        c.push_str("<ul>");
        for l in &d.links {
            let verb = link_verb(l.kind, l.outgoing);
            let (src, dst) = if l.outgoing {
                (i.id, l.other_id)
            } else {
                (l.other_id, i.id)
            };
            let _ = write!(
                c,
                "<li>{verb} <a href=\"/item/{other}\">{shown}</a> {badge} {form}\
                 <input type=\"hidden\" name=\"src\" value=\"{src}\">\
                 <input type=\"hidden\" name=\"kind\" value=\"{kind}\">\
                 <input type=\"hidden\" name=\"dst\" value=\"{dst}\">\
                 <button type=\"submit\" class=\"quiet\" title=\"{remove}\" \
                 aria-label=\"{remove}\">×</button></form></li>",
                other = l.other_id,
                shown = esc(&linked_item(l.other_id, l.other_kind, &l.other_title)),
                badge = status_badge(l.other_status),
                form = item_form(i.id, "unlink", "inline"),
                kind = l.kind.as_str(),
                remove = t("Remove this link")
            );
        }
        c.push_str("</ul>");
    }
    let _ = write!(
        c,
        "<details class=\"act\"><summary>{}</summary>{}<label>#{} <select name=\"rel\">",
        t("Add a link"),
        item_form(i.id, "link", "act"),
        i.id
    );
    for (value, label) in RELATIONS {
        let _ = write!(c, "<option value=\"{value}\">{}</option>", t(label));
    }
    let _ = write!(
        c,
        "</select></label><label>{} <input type=\"number\" name=\"other\" min=\"1\" required>\
         </label><button type=\"submit\">{}</button></form></details></section>",
        t("item #"),
        t("Add")
    );

    if !d.children.is_empty() {
        let tags = store.tags_by_item()?;
        let _ = write!(c, "<section><h2>{}</h2>", t("Children"));
        c.push_str(&item_table(
            &d.children.iter().collect::<Vec<_>>(),
            &tags,
            false,
        ));
        c.push_str("</section>");
    }

    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{}</span></h2>",
        t("History"),
        d.events.len()
    );
    c.push_str(&event_table(&d.events, i.id, &d.returns));
    c.push_str("</section>");

    Ok(layout(
        store,
        &format!("#{} {}", i.id, i.title),
        "item",
        "",
        &c,
    ))
}

/// The link the add form of an item's page makes (#667), by the words of
/// its links (`this blocks #N`, `this is blocked by #N`): the value it
/// sends and its label. [`item_change`] reads the value.
const RELATIONS: &[(&str, &str)] = &[
    ("related", "related to"),
    ("blocks", "blocks"),
    ("blocked_by", "blocked by"),
    ("supersedes", "supersedes"),
    ("superseded_by", "superseded by"),
    ("duplicates", "duplicates"),
    ("duplicated_by", "duplicated by"),
];

/// The start of a form of item `id`'s page (#667): a POST to the page,
/// with this process's token and what the form does (`what`, read by
/// [`item_change`]). The caller closes it.
pub(super) fn item_form(id: i64, what: &str, class: &str) -> String {
    format!(
        "<form method=\"post\" action=\"/item/{id}\" class=\"{class}\">\
         <input type=\"hidden\" name=\"token\" value=\"{}\">\
         <input type=\"hidden\" name=\"do\" value=\"{what}\">",
        form_token()
    )
}

/// Writes what a form of item `id`'s page sent (#667) through `w`, the
/// store opened for it, and says what it did as the query of the page it
/// goes back to (`done=…`). Each is what the CLI's command does, through
/// the same call of the store: `update` ([`edit_patch`]), `status`
/// ([`status_change`]), `link`, `unlink` and `release`. Run inside
/// [`Store::atomically`]: what it reads to check the form against is what
/// it writes over, and a refusal anywhere writes nothing.
pub(super) fn item_change(w: &mut Store, id: i64, form: &Params) -> nomd_core::Result<String> {
    let number = |key: &str| {
        form.get(key)
            .map(|v| v.trim_start_matches('#'))
            .and_then(|v| v.parse::<i64>().ok())
            .ok_or_else(|| Error::Invalid(format!("the form gives no item number in {key}")))
    };
    match form.get("do").unwrap_or_default() {
        "edit" => {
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
            if !text {
                return Ok("done=edit".to_owned());
            }
            // What the new text cites with no link (#239).
            let cited = w.unlinked_citations(id, &w.get_item(id)?.text(), &d.item.text())?;
            Ok(if cited.is_empty() {
                "done=edit".to_owned()
            } else {
                let ids: Vec<String> = cited.iter().map(|i| i.id.to_string()).collect();
                format!("done=edit&cites={}", encode(&ids.join(",")))
            })
        }
        "status" => status_change(w, id, form).map(|()| "done=status".to_owned()),
        "link" => {
            let other = number("other")?;
            let (src, kind, dst) = match form.get("rel").unwrap_or_default() {
                "related" => (id, LinkKind::Related, other),
                "blocks" => (id, LinkKind::Blocks, other),
                "blocked_by" => (other, LinkKind::Blocks, id),
                "supersedes" => (id, LinkKind::Supersedes, other),
                "superseded_by" => (other, LinkKind::Supersedes, id),
                "duplicates" => (id, LinkKind::Duplicates, other),
                "duplicated_by" => (other, LinkKind::Duplicates, id),
                rel => return Err(Error::Invalid(format!("no link {rel:?}"))),
            };
            w.link(src, kind, dst)?;
            Ok("done=link#links".to_owned())
        }
        "unlink" => {
            let (src, dst) = (number("src")?, number("dst")?);
            let kind: LinkKind = form.get("kind").unwrap_or_default().parse()?;
            if src != id && dst != id {
                return Err(Error::Invalid(format!(
                    "the link {src} {kind} {dst} is not #{id}'s"
                )));
            }
            w.unlink(src, kind, dst)?;
            Ok("done=unlink#links".to_owned())
        }
        // The claim the page showed, that holder's exactly: refused if
        // another holds it now, a subagent of the same session included.
        "release" => {
            let Some(holder) = form.get("holder") else {
                return Err(Error::Invalid(
                    "the form does not say whose claim it saw: reload the page and send it \
                     again"
                        .into(),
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
        what => Err(Error::Invalid(format!(
            "the form asks for {what:?}, which this page does not do"
        ))),
    }
}

/// How item `i`'s page reads a link of kind `kind` (#667): from its source
/// (`outgoing`), `blocks`; from its target, `blocked by`.
pub(super) fn link_verb(kind: LinkKind, outgoing: bool) -> &'static str {
    t(match (kind, outgoing) {
        (LinkKind::Blocks, true) => "blocks",
        (LinkKind::Blocks, false) => "blocked by",
        (LinkKind::Related, _) => "related to",
        (LinkKind::Supersedes, true) => "supersedes",
        (LinkKind::Supersedes, false) => "superseded by",
        (LinkKind::Duplicates, true) => "duplicates",
        (LinkKind::Duplicates, false) => "duplicated by",
    })
}

/// A reference of an item, its kind first: a web address as a link out, a
/// stored image as a link to the file, anything else as code. One with a
/// secret, stored before they were refused (#325), comes masked, as text
/// ([`masked_value`]), and so does one the history already has masked: the
/// page shows none (#498).
pub(super) fn reference(kind: RefKind, value: &str) -> String {
    let shown = if let Cow::Owned(masked) = secrets::mask(value) {
        masked_value(&masked)
    } else if value.contains(secrets::MASK_PREFIX) {
        masked_value(value)
    } else if kind == RefKind::Url
        && (value.starts_with("https://") || value.starts_with("http://"))
    {
        format!(
            "<a href=\"{0}\" rel=\"noreferrer noopener\">{0}</a>",
            esc(value)
        )
    } else if kind == RefKind::Image && images::is_stored_name(value) {
        format!("<a href=\"/files/{0}\"><code>{0}</code></a>", esc(value))
    } else {
        format!("<code>{}</code>", esc(value))
    };
    format!("<span class=\"muted\">{kind}</span> {shown}")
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

#[cfg(test)]
mod tests;

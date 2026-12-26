//! The small pieces the pages are made of: links to items, sessions and
//! topics, how a link and a reference of an item read, badges, selects, boxes
//! and notes. Each escapes the text it takes ([`esc`]), but where its doc says
//! it takes HTML; a number, and a name nomd gives (of a class, a field, a
//! kind, a status), it takes as it is.

use std::borrow::Cow;
use std::fmt::{Display, Write as _};

use nomd_core::{Item, Kind, LinkKind, RefKind, Session, Status, images, render, secrets};

use super::i18n::{t, tf};
use super::query::encode;

/// HTML-escaped.
pub(super) fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// `#N`, linking to the item of number `id`.
pub(super) fn item_link(id: impl Display) -> String {
    format!("<a href=\"/item/{id}\">#{id}</a>")
}

/// [`item_link`]s in a row: `#1, #2`.
pub(super) fn item_links(ids: &[i64]) -> String {
    ids.iter().map(item_link).collect::<Vec<_>>().join(", ")
}

/// `session N`, linking to the page of the session of number `id`.
pub(super) fn session_link(id: impl Display) -> String {
    format!("<a href=\"/session/{id}\">{}</a>", tf("session {}", &[&id]))
}

/// A topic, linking to the open items it has.
pub(super) fn tag_link(tag: &str) -> String {
    format!(
        "<a class=\"tag\" href=\"/items?tag={}\">{}</a>",
        encode(tag),
        esc(tag)
    )
}

/// How an item's page reads a link of kind `kind` (#667): from its source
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
        code(value)
    };
    format!("<span class=\"muted\">{kind}</span> {shown}")
}

/// A value of the history that held a secret, masked (`[secret: <kind>]`),
/// as text and never as a link: the history keeps no secret (#169). An
/// event's target written before #325 may hold a reference with one, so a
/// reference or a topic read from the target is masked where it is shown
/// (#498).
pub(super) fn masked_value(masked: &str) -> String {
    code(masked)
}

pub(super) fn kind_badge(k: Kind) -> String {
    format!("<span class=\"badge k-{k}\">{}</span>", kind_label(k))
}

/// The kind as shown; the value in URLs and forms stays `k.as_str()`.
pub(super) fn kind_label(k: Kind) -> &'static str {
    t(k.as_str())
}

pub(super) fn status_badge(s: Status) -> String {
    format!(
        "<span class=\"badge st-{}\">{}</span>",
        s.as_str(),
        status_label(s)
    )
}

pub(super) fn status_label(s: Status) -> &'static str {
    t(match s {
        Status::InProgress => "in progress",
        Status::Review => "in review",
        Status::AwaitingOwner => "waiting on the owner",
        s => s.as_str(),
    })
}

/// The badge of a handoff nomd wrote, with how it did in its title; none for
/// one the agent recorded.
pub(super) fn automatic_badge(s: &Session) -> Option<String> {
    render::handoff_source(s).map(|how| {
        format!(
            "<span class=\"badge st-auto\" title=\"{}\">{}</span>",
            esc(how),
            t("automatic")
        )
    })
}

/// An item's due date, with its period if it recurs (#122).
pub(super) fn due_text(i: &Item) -> Option<String> {
    let due = esc(i.due.as_deref()?);
    Some(match i.every {
        Some(n) => tf("{}, every {} days", &[&due, &n]),
        None => due,
    })
}

/// A fact of a `<dl>`: its name and what it is, both HTML.
pub(super) fn fact(label: &str, said: &str) -> String {
    format!("<dt>{label}</dt><dd>{said}</dd>")
}

/// `text` as code.
pub(super) fn code(text: &str) -> String {
    format!("<code>{}</code>", esc(text))
}

/// What a list with nothing in it says instead (HTML).
pub(super) fn empty(said: &str) -> String {
    format!("<p class=\"empty\">{said}</p>")
}

/// A note, in small, under a title or a form (HTML).
pub(super) fn note(said: &str) -> String {
    format!("<p class=\"note\">{said}</p>")
}

/// A table of class `class` (none, when empty): the heads of its columns
/// ([`th`], [`th_num`]) and its rows (HTML).
pub(super) fn table(class: &str, heads: &[String], rows: &str) -> String {
    let class = if class.is_empty() {
        String::new()
    } else {
        format!(" class=\"{class}\"")
    };
    format!(
        "<table{class}><thead><tr>{}</tr></thead><tbody>{rows}</tbody></table>",
        heads.concat()
    )
}

/// The head of a column (HTML).
pub(super) fn th(label: &str) -> String {
    format!("<th>{label}</th>")
}

/// The head of a column of numbers (HTML).
pub(super) fn th_num(label: &str) -> String {
    format!("<th class=\"num\">{label}</th>")
}

/// The start of a section: its title (HTML), and how many it has. The caller
/// closes it.
pub(super) fn section_head(title: &str, count: impl Display) -> String {
    format!("<section><h2>{title} <span class=\"count\">{count}</span></h2>")
}

/// A select of a filter, its label (HTML) before it; `any` is its first
/// option, which filters nothing.
pub(super) fn select<'a>(
    name: &str,
    label: &str,
    any: &str,
    current: Option<&str>,
    choices: impl Iterator<Item = (&'a str, &'a str)>,
) -> String {
    format!(
        "<label>{label} <select name=\"{name}\"><option value=\"\">{}</option>{}</select></label>",
        esc(any),
        options(current, choices)
    )
}

/// The options of a select, each its value and how it reads; `current` is the
/// one selected.
pub(super) fn options<V: AsRef<str>, L: AsRef<str>>(
    current: Option<&str>,
    choices: impl Iterator<Item = (V, L)>,
) -> String {
    let mut c = String::new();
    for (value, label) in choices {
        let value = value.as_ref();
        let selected = if current == Some(value) {
            " selected"
        } else {
            ""
        };
        let _ = write!(
            c,
            "<option value=\"{}\"{selected}>{}</option>",
            esc(value),
            esc(label.as_ref())
        );
    }
    c
}

/// A box that sends `name=value` when it is checked, its label (HTML) after
/// it.
pub(super) fn checkbox(name: &str, value: impl Display, on: bool, label: &str) -> String {
    format!(
        "<label><input type=\"checkbox\" name=\"{name}\" value=\"{value}\"{}> {label}</label>",
        checked(on)
    )
}

pub(super) fn checked(on: bool) -> &'static str {
    if on { " checked" } else { "" }
}

/// The field of a page's filter with how many of the newest sessions it goes
/// through.
pub(super) fn limit_field(limit: usize) -> String {
    format!(
        "<label>{}</label>",
        tf(
            "Show {} sessions",
            &[&format!(
                "<input type=\"number\" name=\"limit\" min=\"1\" value=\"{limit}\">"
            )]
        )
    )
}

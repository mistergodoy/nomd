//! The history of an item's page, its events, newest first; and how an
//! event is drawn, there and in a session's log: what it is about and its
//! value before and after.

use std::borrow::Cow;
use std::fmt::Write as _;

use nomd_core::{Event, LinkKind, PriorityBy, RefKind, ReturnedPriority, render, secrets};

use super::i18n::{t, tf};
use super::item::{link_verb, reference};
use super::layout::{esc, tag_link};
use super::markdown::text;

/// An event's value longer than this, in characters, folds into a
/// `<details>`.
const EVENT_VALUE_MAX: usize = 160;

/// Item `item`'s history (`events`, oldest first), newest first. A link,
/// file or topic event shows what it is about in the Change column, as the
/// item's links and references read it (#498): those events carry it in
/// `events.target_id`, and a link's has no value before and after (it read
/// ∅ → ∅), a file's only the bare value (without its kind).
pub(super) fn event_table(
    events: &[Event],
    item: i64,
    returns: &[(i64, ReturnedPriority)],
) -> String {
    if events.is_empty() {
        return format!("<p class=\"empty\">{}</p>", t("No events."));
    }
    let mut out = format!(
        "<table class=\"events\"><thead><tr><th>{}</th><th>{}</th><th>{}</th>\
         <th>{}</th><th>{}</th></tr></thead><tbody>",
        t("When"),
        t("What"),
        t("Change"),
        t("Session"),
        t("Branch")
    );
    // Newest first, as a log is read.
    for e in events.iter().rev() {
        let reverted = if e.reverted_at.is_some() {
            " class=\"reverted\""
        } else {
            ""
        };
        let what = match &e.field {
            Some(f) => format!(
                "{} {} <code>{}</code>",
                esc(&e.target_type),
                esc(&e.action),
                esc(f)
            ),
            None => format!("{} {}", esc(&e.target_type), esc(&e.action)),
        };
        let mut changed = event_object(e, Some(item))
            .unwrap_or_else(|| before_after(e.old_value.as_deref(), e.new_value.as_deref()));
        // A return from review says what it did to the priority, and who
        // decided it (#691), with its status.
        if let Some((_, r)) = returns.iter().find(|(event, _)| *event == e.id) {
            let _ = write!(
                changed,
                " <span class=\"muted\">({})</span>",
                return_said(r)
            );
        }
        // An approval or answer of the owner's from a terminal with no
        // session (#593).
        if let Some(a) = e.at_terminal(events) {
            let _ = write!(changed, " <span class=\"muted\">({})</span>", t(a.said()));
        }
        let _ = write!(
            out,
            "<tr{reverted}><td class=\"when\">{}</td><td>{what}</td><td>{changed}</td><td>{}</td><td>{}</td></tr>",
            esc(&render::time(&e.at)),
            e.session_id.map(|s| s.to_string()).unwrap_or_default(),
            esc(e.branch.as_deref().unwrap_or(""))
        );
    }
    out.push_str("</tbody></table>");
    out
}

/// What a return from review did to the priority (#659), and who decided
/// it (#691), as the history of an item's page says it with the return's
/// status: `ReturnedPriority::said`, in the page's language; why no one
/// decided stays as the return recorded it.
fn return_said(r: &ReturnedPriority) -> String {
    let change = if r.before == r.after {
        tf("priority of what is left: P{} kept", &[&r.after])
    } else {
        tf(
            "priority of what is left: P{} -> P{}",
            &[&r.before, &r.after],
        )
    };
    let by = match &r.by {
        None | Some(PriorityBy::Kept(None)) => String::new(),
        Some(PriorityBy::Given) => t(", given with the return").to_owned(),
        Some(PriorityBy::Jev(p)) => tf(", Jev's pick ({})", &[&format!("{p:.2}")]),
        Some(PriorityBy::Kept(Some(why))) => format!(": {}", esc(why)),
    };
    format!("{}{by}", esc(&change))
}

/// What a link, file or topic event is about (#498), from its
/// `events.target_id` as the store writes it (`src:dst:kind`,
/// `N:kind:value`, `N:topic`): the link as the links of item `item`'s page
/// read it (`blocked by #3`), or `#src kind #dst` with no item or one at
/// neither end; the file, commit, address or image with its kind; the
/// topic. A reference or topic with a secret comes masked, as text
/// ([`masked_value`]). `None` for an event of another kind, or a target
/// written otherwise.
pub(super) fn event_object(e: &Event, item: Option<i64>) -> Option<String> {
    let number = |n: i64| format!("<a href=\"/item/{n}\">#{n}</a>");
    match e.target_type.as_str() {
        "link" => {
            let mut parts = e.target_id.splitn(3, ':');
            let src: i64 = parts.next()?.parse().ok()?;
            let dst: i64 = parts.next()?.parse().ok()?;
            let kind: LinkKind = parts.next()?.parse().ok()?;
            Some(match item {
                Some(i) if i == src => format!("{} {}", link_verb(kind, true), number(dst)),
                Some(i) if i == dst => format!("{} {}", link_verb(kind, false), number(src)),
                _ => format!("{} {} {}", number(src), esc(kind.as_str()), number(dst)),
            })
        }
        "ref" => {
            let mut parts = e.target_id.splitn(3, ':');
            parts.next()?.parse::<i64>().ok()?;
            let kind: RefKind = parts.next()?.parse().ok()?;
            Some(reference(kind, parts.next()?))
        }
        "tag" => {
            let (n, topic) = e.target_id.split_once(':')?;
            n.parse::<i64>().ok()?;
            Some(match secrets::mask(topic) {
                Cow::Borrowed(_) => tag_link(topic),
                Cow::Owned(masked) => masked_value(&masked),
            })
        }
        _ => None,
    }
}

/// A value of the history that held a secret, masked (`[secret: <kind>]`),
/// as text and never as a link: the history keeps no secret (#169). An
/// event's target written before #325 may hold a reference with one, so a
/// reference or a topic read from the target is masked where it is shown
/// (#498).
pub(super) fn masked_value(masked: &str) -> String {
    format!("<code>{}</code>", esc(masked))
}

/// A value before and after, each as [`text`]: `old → new`, with `∅` for
/// none, or the new one alone where there was none. Folded when either is
/// over [`EVENT_VALUE_MAX`] characters.
pub(super) fn before_after(old: Option<&str>, new: Option<&str>) -> String {
    let long = old.is_some_and(|o| o.chars().count() > EVENT_VALUE_MAX)
        || new.is_some_and(|n| n.chars().count() > EVENT_VALUE_MAX);
    let side =
        |v: Option<&str>| v.map_or_else(|| "<span class=\"muted\">∅</span>".to_owned(), text);
    if long {
        let mut s = format!("<details><summary>{}</summary>", t("long text changed"));
        if let Some(o) = old {
            let _ = write!(s, "<div class=\"old body\">{}</div>", text(o));
        }
        if let Some(n) = new {
            let _ = write!(s, "<div class=\"body\">{}</div>", text(n));
        }
        s.push_str("</details>");
        return s;
    }
    match (old, new) {
        (None, Some(n)) => format!("<span class=\"body\">{}</span>", text(n)),
        _ => format!(
            "<span class=\"old\">{}</span> → <span>{}</span>",
            side(old),
            side(new)
        ),
    }
}

#[cfg(test)]
mod tests;

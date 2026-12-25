//! `/items`: every item, filtered, and the tables of items of the other pages.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use nomd_core::{Error, Item, ItemFilter, Kind, Status, Store, render};

use super::Res;
use super::i18n::{t, tf};
use super::layout::{
    checked, due_text, esc, kind_badge, kind_label, layout, select, status_badge, status_label,
    tag_link,
};
use super::query::Query;

/// The item filters, as read from the query string.
#[derive(Debug, Default)]
struct ItemQuery {
    text: Option<String>,
    kinds: Vec<Kind>,
    statuses: Vec<Status>,
    priorities: Vec<u8>,
    tag: Option<String>,
    branch: Option<String>,
    closed: bool,
    archived: bool,
    sort: Option<String>,
}

impl ItemQuery {
    fn from(q: &Query) -> Self {
        ItemQuery {
            text: q.get("q").map(str::to_owned),
            kinds: q.all("kind").filter_map(|k| k.parse().ok()).collect(),
            statuses: q.all("status").filter_map(|s| s.parse().ok()).collect(),
            priorities: q
                .all("p")
                .filter_map(|p| p.trim_start_matches(['P', 'p']).parse().ok())
                .filter(|p| *p <= 4)
                .collect(),
            tag: q.get("tag").map(str::to_owned),
            branch: q.get("branch").map(str::to_owned),
            closed: q.flag("closed"),
            archived: q.flag("archived"),
            sort: q.get("sort").map(str::to_owned),
        }
    }

    fn keeps(&self, i: &Item, tags: &BTreeMap<i64, Vec<String>>, tag: Option<&str>) -> bool {
        let status_ok = if self.statuses.is_empty() {
            self.closed || !i.status.is_closed()
        } else {
            self.statuses.contains(&i.status)
        };
        status_ok
            && (self.archived || !i.archived)
            && (self.kinds.is_empty() || self.kinds.contains(&i.kind))
            && (self.priorities.is_empty() || self.priorities.contains(&i.priority))
            && self
                .branch
                .as_deref()
                .is_none_or(|b| i.origin_branch.as_deref() == Some(b))
            && tag.is_none_or(|t| tags.get(&i.id).is_some_and(|ts| ts.iter().any(|x| x == t)))
    }
}

pub(super) fn items(store: &Store, q: &Query) -> Res {
    let f = ItemQuery::from(q);
    let tags = store.tags_by_item()?;
    let (_, topics) = store.list_topics()?;
    // The filter of ls and search (#259): a topic's alias, or another
    // spelling of its name, finds the topic. A word that is neither a topic
    // nor a stored tag (typed in the address) stays as written and finds
    // nothing: the page's menu shows the topics there are.
    let tag = match f.tag.as_deref().map(|t| (t, store.filter_tag(t))) {
        None => None,
        Some((_, Ok(name))) => Some(name),
        Some((t, Err(Error::Invalid(_)))) => Some(t.to_owned()),
        Some((_, Err(e))) => return Err(e),
    };

    let mut found: Vec<Item> = match &f.text {
        Some(text) => store
            .search(text, 10_000)?
            .into_iter()
            .map(|h| h.item)
            .collect(),
        None => store.list_items(&ItemFilter {
            statuses: Status::ALL.to_vec(),
            include_archived: true,
            ..ItemFilter::default()
        })?,
    };
    // Branch choices come from every item, before filtering.
    let all_branches: BTreeSet<String> = store
        .list_items(&ItemFilter {
            statuses: Status::ALL.to_vec(),
            include_archived: true,
            ..ItemFilter::default()
        })?
        .into_iter()
        .filter_map(|i| i.origin_branch)
        .collect();
    found.retain(|i| f.keeps(i, &tags, tag.as_deref()));
    match f.sort.as_deref() {
        Some("updated") => {
            found.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)))
        }
        Some("created") => {
            found.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)))
        }
        Some("id") => found.sort_by_key(|i| i.id),
        Some("priority") => found.sort_by(|a, b| {
            (a.priority, a.kind.rank(), &a.created_at, a.id).cmp(&(
                b.priority,
                b.kind.rank(),
                &b.created_at,
                b.id,
            ))
        }),
        _ => {} // search: relevance; otherwise already by priority
    }

    let mut c = String::new();
    c.push_str("<form class=\"filters\" method=\"get\" action=\"/items\">");
    let _ = write!(
        c,
        "<label class=\"wide\">{} <input type=\"search\" name=\"q\" value=\"{}\" \
         placeholder=\"{}\"></label>",
        t("Text"),
        esc(f.text.as_deref().unwrap_or("")),
        t("words, prefix*, &quot;a phrase&quot;")
    );
    let _ = write!(c, "<fieldset><legend>{}</legend>", t("Kind"));
    for k in Kind::ALL {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"kind\" value=\"{k}\"{}> {}</label>",
            checked(f.kinds.contains(k)),
            kind_label(*k)
        );
    }
    let _ = write!(c, "</fieldset><fieldset><legend>{}</legend>", t("Status"));
    for s in Status::ALL {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"status\" value=\"{s}\"{}> {}</label>",
            checked(f.statuses.contains(s)),
            status_label(*s)
        );
    }
    let _ = write!(c, "</fieldset><fieldset><legend>{}</legend>", t("Priority"));
    for p in 0..=4u8 {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"p\" value=\"{p}\"{}> P{p}</label>",
            checked(f.priorities.contains(&p))
        );
    }
    c.push_str("</fieldset>");
    // Topics, then tags in use that are not topics (from before them).
    let mut tag_options: Vec<(String, String)> = topics
        .iter()
        .map(|t| (t.name.clone(), t.name.clone()))
        .collect();
    let in_use: BTreeSet<&String> = tags.values().flatten().collect();
    for t in in_use {
        if !topics.iter().any(|tp| &tp.name == t) {
            tag_options.push((t.clone(), tf("{} (not a topic)", &[t])));
        }
    }
    c.push_str(&select(
        "tag",
        t("Topic"),
        t("any"),
        tag.as_deref(),
        tag_options.iter().map(|(v, l)| (v.as_str(), l.as_str())),
    ));
    c.push_str(&select(
        "branch",
        t("Branch"),
        t("any"),
        f.branch.as_deref(),
        all_branches.iter().map(|b| (b.as_str(), b.as_str())),
    ));
    let sorts = [
        ("priority", t("priority")),
        ("updated", t("last updated")),
        ("created", t("newest")),
        ("id", "id"),
    ];
    let default_sort = if f.text.is_some() {
        t("relevance")
    } else {
        t("priority")
    };
    c.push_str(&select(
        "sort",
        t("Order"),
        default_sort,
        f.sort.as_deref(),
        sorts
            .into_iter()
            .filter(|(v, _)| f.text.is_some() || *v != "priority"),
    ));
    let _ = write!(
        c,
        "<label><input type=\"checkbox\" name=\"closed\" value=\"1\"{}> {}</label>\
         <label><input type=\"checkbox\" name=\"archived\" value=\"1\"{}> {}</label>\
         <button>{}</button> <a href=\"/items\">{}</a></form>",
        checked(f.closed),
        t("Include closed"),
        checked(f.archived),
        t("Include archived"),
        t("Filter"),
        t("Clear")
    );
    let _ = write!(
        c,
        "<p class=\"count-line\">{}</p>",
        tf("{} item(s)", &[&found.len()])
    );
    c.push_str(&item_table(&found.iter().collect::<Vec<_>>(), &tags, true));

    let (title, nav, intro) = match (f.kinds.as_slice(), f.statuses.as_slice()) {
        // Its tab, right of TODO (#666): the work in review, of any kind.
        ([], [Status::Review]) => (
            "In review",
            "review",
            "Done and submitted: another conversation approves or returns each \
             (start with review).",
        ),
        ([Kind::Task], _) => ("Tasks", "task", "Work to do."),
        ([Kind::Bug], _) => ("Bugs", "bug", "Defects found."),
        ([Kind::Debt], _) => (
            "Debts",
            "debt",
            "Technical debt: what a TECH_DEBT.md used to hold.",
        ),
        ([Kind::Decision], _) => (
            "Decisions",
            "decision",
            "Decisions and their reasons: the decision log (ADRs).",
        ),
        ([Kind::Note], _) => (
            "Notes",
            "note",
            "Notes and lessons: what NOTES.md used to hold.",
        ),
        _ => ("Items", "items", "Every item, filtered."),
    };
    Ok(layout(store, t(title), nav, t(intro), &c))
}

pub(super) fn item_table(
    items: &[&Item],
    tags: &BTreeMap<i64, Vec<String>>,
    with_branch: bool,
) -> String {
    item_table_noted(items, tags, with_branch, &BTreeMap::new())
}

/// [`item_table`] with a note (HTML) under some titles, by item id.
pub(super) fn item_table_noted(
    items: &[&Item],
    tags: &BTreeMap<i64, Vec<String>>,
    with_branch: bool,
    notes: &BTreeMap<i64, String>,
) -> String {
    if items.is_empty() {
        return format!("<p class=\"empty\">{}</p>", t("Nothing here."));
    }
    let mut out = format!(
        "<table class=\"items\"><thead><tr><th>#</th><th>P</th><th>{}</th><th>{}</th>\
         <th>{}</th><th>{}</th>",
        t("Kind"),
        t("Status"),
        t("Title"),
        t("Topics")
    );
    if with_branch {
        let _ = write!(out, "<th>{}</th>", t("Branch"));
    }
    let _ = write!(out, "<th>{}</th></tr></thead><tbody>", t("Updated"));
    for i in items {
        let closed = if i.status.is_closed() {
            " class=\"closed\""
        } else {
            ""
        };
        let _ = write!(
            out,
            "<tr{closed}><td class=\"num\"><a href=\"/item/{0}\">#{0}</a></td><td>P{1}</td>\
             <td>{2}</td><td>{3}</td><td><a href=\"/item/{0}\">{4}</a>",
            i.id,
            i.priority,
            kind_badge(i.kind),
            status_badge(i.status),
            esc(&i.title)
        );
        if let Some(r) = &i.blocked_reason {
            let line = if i.status == Status::AwaitingOwner {
                tf("asks the owner: {}", &[&esc(r)])
            } else {
                tf("waiting on: {}", &[&esc(r)])
            };
            let _ = write!(out, "<div class=\"note\">{line}</div>");
        }
        if let Some(n) = &i.review_note {
            let _ = write!(
                out,
                "<div class=\"note\">{}</div>",
                if i.status == Status::Discarded {
                    tf("why discarded: {}", &[&esc(n)])
                } else {
                    tf("returned from review: {}", &[&esc(n)])
                }
            );
        }
        if let Some(n) = notes.get(&i.id) {
            let _ = write!(out, "<div class=\"note\">{n}</div>");
        }
        if let Some(due) = due_text(i)
            && !i.status.is_closed()
        {
            let _ = write!(out, "<div class=\"note\">{}</div>", tf("due: {}", &[&due]));
        }
        if let Some(c) = &i.claimed_by {
            let _ = write!(
                out,
                "<div class=\"note\">{}</div>",
                tf("claimed by {}", &[&esc(c)])
            );
        }
        if i.archived {
            let _ = write!(out, " <span class=\"badge\">{}</span>", t("archived"));
        }
        out.push_str("</td><td>");
        for tag in tags.get(&i.id).into_iter().flatten() {
            out.push_str(&tag_link(tag));
            out.push(' ');
        }
        out.push_str("</td>");
        if with_branch {
            let _ = write!(
                out,
                "<td>{}</td>",
                esc(i.origin_branch.as_deref().unwrap_or(""))
            );
        }
        let _ = write!(
            out,
            "<td class=\"when\">{}</td></tr>",
            esc(&render::time(&i.updated_at))
        );
    }
    out.push_str("</tbody></table>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::{Kept, NewItem};

    use crate::web::tests::{get, ids, store};

    #[test]
    fn item_filters() {
        let s = store();
        assert_eq!(ids(&get(&s, "/items")), vec![1, 2]);
        assert_eq!(ids(&get(&s, "/items?closed=1")), vec![1, 2, 3]);
        assert_eq!(ids(&get(&s, "/items?kind=decision")), vec![2]);
        assert_eq!(
            ids(&get(&s, "/items?kind=task&kind=note&closed=1")),
            vec![1, 3]
        );
        assert_eq!(ids(&get(&s, "/items?status=discarded")), vec![3]);
        assert_eq!(ids(&get(&s, "/items?p=1")), vec![1]);
        assert_eq!(ids(&get(&s, "/items?tag=parser")), vec![1]);
        // An alias, or another spelling of the name, finds its topic (#259).
        assert_eq!(ids(&get(&s, "/items?tag=parsing")), vec![1]);
        assert_eq!(ids(&get(&s, "/items?tag=Parsers")), vec![1]);
        // A word that is no topic finds nothing, and the page still shows.
        let p = get(&s, "/items?tag=nope");
        assert_eq!((p.status, ids(&p)), (200, Vec::<i64>::new()));
        assert_eq!(ids(&get(&s, "/items?branch=main")), vec![1, 2]);
        assert_eq!(ids(&get(&s, "/items?branch=feat")), Vec::<i64>::new());
        assert_eq!(ids(&get(&s, "/items?sort=id&closed=1")), vec![1, 2, 3]);
    }

    #[test]
    fn due_dates_show_in_the_list_and_on_the_item() {
        // #122.
        let mut s = store();
        let mut n = NewItem::new(Kind::Task, "Weekly review");
        n.due = Some("2026-12-13".into());
        n.every = Some(7);
        let id = s.create_item(n).unwrap();
        assert!(
            get(&s, "/todo")
                .body
                .contains("due: 2026-12-13, every 7 days")
        );
        let page = get(&s, &format!("/item/{id}")).body;
        assert!(
            page.contains("<dt>Due</dt><dd>2026-12-13, every 7 days</dd>"),
            "{page}"
        );
        let pt = get(&s, "/pt/todo").body;
        assert!(pt.contains("prazo: 2026-12-13, a cada 7 dias"), "{pt}");
    }

    #[test]
    fn text_search_uses_the_core_search() {
        let s = store();
        // Accent-free, stemmed: "sqlite" finds the decision.
        assert_eq!(ids(&get(&s, "/items?q=sqlite")), vec![2]);
        // Closed items only with the box ticked.
        assert_eq!(ids(&get(&s, "/items?q=parsing")), Vec::<i64>::new());
        assert_eq!(ids(&get(&s, "/items?q=parsing&closed=1")), vec![3]);
    }

    #[test]
    fn kind_pages_have_their_own_title() {
        let s = store();
        let p = get(&s, "/items?kind=decision");
        assert!(p.body.contains("<h1>Decisions</h1>"));
        // A view of the items: Items stays active in the menu, the kind is a tab.
        assert!(
            p.body
                .contains("<a href=\"/items\" class=\"active\">Items</a>")
        );
        assert!(p.body.contains("<nav class=\"tabs\""));
        assert!(
            get(&s, "/todo")
                .body
                .contains("<a href=\"/todo\" class=\"active\">TODO</a>")
        );
        assert!(get(&s, "/item/1").body.contains("<nav class=\"tabs\""));
        assert!(!get(&s, "/rules").body.contains("<nav class=\"tabs\""));
        assert!(
            p.body
                .contains("href=\"/items?kind=decision\" class=\"active\"")
        );
    }

    /// The work in review has its tab, right of TODO (#666): the list
    /// filtered by that status, of any kind, with a title of its own.
    #[test]
    fn review_tab_lists_the_work_in_review() {
        let mut s = store();
        let holder = s.actor().holder();
        let kept = Kept::Nothing("nothing to keep".into());
        let mut submitted = Vec::new();
        for (kind, title) in [(Kind::Task, "Submitted task"), (Kind::Bug, "Fixed bug")] {
            let id = s.create_item(NewItem::new(kind, title)).unwrap();
            s.start_item(Some(id), &holder).unwrap();
            s.submit_review(id, Some("Fixed in abc123"), Some(&kept))
                .unwrap();
            submitted.push(id);
        }
        let p = get(&s, "/items?status=review");
        assert_eq!(p.status, 200);
        let mut listed = ids(&p);
        listed.sort_unstable();
        assert_eq!(listed, submitted);
        assert!(p.body.contains("<h1>In review</h1>"));
        assert!(
            p.body
                .contains("<a href=\"/items?status=review\" class=\"active\">In review</a>")
        );
        // Items stays active in the menu: a view of the items.
        assert!(
            p.body
                .contains("<a href=\"/items\" class=\"active\">Items</a>")
        );
        // Right of TODO, on every item view.
        let tabs = get(&s, "/items").body;
        let at = |href: &str| tabs.find(&format!("href=\"{href}\"")).unwrap();
        assert!(at("/todo") < at("/items?status=review"));
        assert!(at("/items?status=review") < at("/items?kind=task"));
        // Narrowed to a kind, it is that kind's tab.
        let bugs = get(&s, "/items?status=review&kind=bug");
        assert_eq!(ids(&bugs), vec![submitted[1]]);
        assert!(bugs.body.contains("<h1>Bugs</h1>"));
        // In Portuguese.
        let pt = get(&s, "/pt/items?status=review").body;
        assert!(pt.contains("<h1>Em revisão</h1>"));
        assert!(pt.contains("<a href=\"/pt/items?status=review\" class=\"active\">Em revisão</a>"));
    }
}

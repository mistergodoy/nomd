//! `/items`: every item, filtered, and the tables of items of the other pages.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use nomd_core::topics::Topic;
use nomd_core::{Error, Item, ItemFilter, Kind, Progress, Status, Store, render};

use super::i18n::{t, tf};
use super::layout::layout;
use super::pieces::{
    checkbox, due_text, empty, esc, item_link, kind_badge, kind_label, select, status_badge,
    status_label, table, tag_link, th,
};
use super::query::Params;
use super::{Res, Tags};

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
    fn from(q: &Params) -> Self {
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

    fn keeps(&self, i: &Item, tags: &Tags, tag: Option<&str>) -> bool {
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

    /// The order asked for; with none, or one it does not know, they stay as
    /// they come: a search by relevance, the list by priority.
    fn order(&self, items: &mut [Item]) {
        match self.sort.as_deref() {
            Some("updated") => {
                items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)))
            }
            Some("created") => {
                items.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)))
            }
            Some("id") => items.sort_by_key(|i| i.id),
            Some("priority") => items.sort_by(|a, b| {
                (a.priority, a.kind.rank(), &a.created_at, a.id).cmp(&(
                    b.priority,
                    b.kind.rank(),
                    &b.created_at,
                    b.id,
                ))
            }),
            _ => {}
        }
    }

    /// The form of the filter; `tag`: the topic it found ([`topic_filter`]).
    fn form(
        &self,
        topics: &[Topic],
        tags: &Tags,
        tag: Option<&str>,
        branches: &BTreeSet<String>,
    ) -> String {
        let mut c = format!(
            "<form class=\"filters\" method=\"get\" action=\"/items\">\
             <label class=\"wide\">{} <input type=\"search\" name=\"q\" value=\"{}\" \
             placeholder=\"{}\"></label>",
            t("Text"),
            esc(self.text.as_deref().unwrap_or("")),
            t("words, prefix*, &quot;a phrase&quot;")
        );
        let _ = write!(c, "<fieldset><legend>{}</legend>", t("Kind"));
        for k in Kind::ALL {
            c.push_str(&checkbox("kind", k, self.kinds.contains(k), kind_label(*k)));
        }
        let _ = write!(c, "</fieldset><fieldset><legend>{}</legend>", t("Status"));
        for s in Status::ALL {
            let on = self.statuses.contains(s);
            c.push_str(&checkbox("status", s, on, status_label(*s)));
        }
        let _ = write!(c, "</fieldset><fieldset><legend>{}</legend>", t("Priority"));
        for p in 0..=4u8 {
            let on = self.priorities.contains(&p);
            c.push_str(&checkbox("p", p, on, &format!("P{p}")));
        }
        c.push_str("</fieldset>");
        let tag_options = tag_options(topics, tags);
        c.push_str(&select(
            "tag",
            t("Topic"),
            t("any"),
            tag,
            tag_options.iter().map(|(v, l)| (*v, l.as_str())),
        ));
        c.push_str(&select(
            "branch",
            t("Branch"),
            t("any"),
            self.branch.as_deref(),
            branches.iter().map(|b| (b.as_str(), b.as_str())),
        ));
        // By priority is an order of its own only for a search: the list
        // comes so.
        let default_sort = if self.text.is_some() {
            t("relevance")
        } else {
            t("priority")
        };
        let sorts = [
            ("priority", t("priority")),
            ("updated", t("last updated")),
            ("created", t("newest")),
            ("id", "id"),
        ];
        c.push_str(&select(
            "sort",
            t("Order"),
            default_sort,
            self.sort.as_deref(),
            sorts
                .into_iter()
                .filter(|(v, _)| self.text.is_some() || *v != "priority"),
        ));
        let _ = write!(
            c,
            "{}{}<button>{}</button> <a href=\"/items\">{}</a></form>",
            checkbox("closed", 1, self.closed, t("Include closed")),
            checkbox("archived", 1, self.archived, t("Include archived")),
            t("Filter"),
            t("Clear")
        );
        c
    }

    /// The view of the items the filter is: its title, its tab and what it
    /// says of them.
    fn view(&self) -> (&'static str, &'static str, &'static str) {
        match (self.kinds.as_slice(), self.statuses.as_slice()) {
            // Its tab, right of TODO (#666): the work in review, of any kind.
            ([], [Status::Review]) => (
                t("In review"),
                "review",
                t(
                    "Done and submitted: another conversation approves or returns each \
                     (start with review).",
                ),
            ),
            ([Kind::Task], _) => (t("Tasks"), "task", t("Work to do.")),
            ([Kind::Bug], _) => (t("Bugs"), "bug", t("Defects found.")),
            ([Kind::Debt], _) => (
                t("Debts"),
                "debt",
                t("Technical debt: what a TECH_DEBT.md used to hold."),
            ),
            ([Kind::Decision], _) => (
                t("Decisions"),
                "decision",
                t("Decisions and their reasons: the decision log (ADRs)."),
            ),
            ([Kind::Note], _) => (
                t("Notes"),
                "note",
                t("Notes and lessons: what NOTES.md used to hold."),
            ),
            _ => (t("Items"), "items", t("Every item, filtered.")),
        }
    }
}

pub(super) fn items(store: &Store, q: &Params) -> Res {
    let f = ItemQuery::from(q);
    let tags = store.tags_by_item()?;
    let (_, topics) = store.list_topics()?;
    let tag = topic_filter(store, &f)?;
    let every = store.list_items(&ItemFilter {
        statuses: Status::ALL.to_vec(),
        include_archived: true,
        ..ItemFilter::default()
    })?;
    // Branch choices come from every item, before filtering.
    let branches: BTreeSet<String> = every
        .iter()
        .filter_map(|i| i.origin_branch.clone())
        .collect();
    let mut found = match &f.text {
        Some(text) => store.search(text, 10_000)?,
        None => every,
    };
    found.retain(|i| f.keeps(i, &tags, tag.as_deref()));
    f.order(&mut found);

    let mut c = f.form(&topics, &tags, tag.as_deref(), &branches);
    let _ = write!(
        c,
        "<p class=\"count-line\">{}</p>",
        tf("{} item(s)", &[&found.len()])
    );
    let progress: BTreeMap<i64, String> = store
        .progress_by_item()?
        .into_iter()
        .map(|(id, p)| (id, progress_text(p)))
        .collect();
    let found: Vec<&Item> = found.iter().collect();
    c.push_str(&item_table_noted(&found, &tags, true, &progress));
    let (title, nav, intro) = f.view();
    Ok(layout(store, title, nav, intro, &c))
}

/// The topic asked for, as the filter of `ls` and `search` finds it (#259): by
/// an alias, or another spelling of its name. A word that is neither a topic
/// nor a stored tag (typed in the address) stays as written and finds nothing:
/// the page's menu shows the topics there are.
fn topic_filter(store: &Store, f: &ItemQuery) -> nomd_core::Result<Option<String>> {
    let Some(word) = &f.tag else {
        return Ok(None);
    };
    match store.filter_tag(word) {
        Ok(name) => Ok(Some(name)),
        Err(Error::Invalid(_)) => Ok(Some(word.clone())),
        Err(e) => Err(e),
    }
}

/// The topics to choose from, each with how it reads: the project's, then the
/// tags in use that are not topics (from before them).
fn tag_options<'a>(topics: &'a [Topic], tags: &'a Tags) -> Vec<(&'a str, String)> {
    let named = |tag: &str| topics.iter().any(|topic| topic.name == tag);
    let in_use: BTreeSet<&String> = tags.values().flatten().collect();
    let mut options: Vec<(&str, String)> = topics
        .iter()
        .map(|topic| (topic.name.as_str(), topic.name.clone()))
        .collect();
    options.extend(
        in_use
            .into_iter()
            .filter(|tag| !named(tag))
            .map(|tag| (tag.as_str(), tf("{} (not a topic)", &[tag]))),
    );
    options
}

/// How far the work under an item is: `3 of 8 done` (#905).
pub(super) fn progress_text(p: Progress) -> String {
    tf("{} of {} done", &[&p.done, &p.total])
}

pub(super) fn item_table(items: &[&Item], tags: &Tags, with_branch: bool) -> String {
    item_table_noted(items, tags, with_branch, &BTreeMap::new())
}

/// [`item_table`] with a note (HTML) under some titles, by item id.
pub(super) fn item_table_noted(
    items: &[&Item],
    tags: &Tags,
    with_branch: bool,
    notes: &BTreeMap<i64, String>,
) -> String {
    if items.is_empty() {
        return empty(t("Nothing here."));
    }
    let mut heads = vec![
        th("#"),
        th("P"),
        th(t("Kind")),
        th(t("Status")),
        th(t("Title")),
        th(t("Topics")),
    ];
    if with_branch {
        heads.push(th(t("Branch")));
    }
    heads.push(th(t("Updated")));
    let rows: String = items
        .iter()
        .map(|i| {
            let topics = tags.get(&i.id).map_or(&[][..], Vec::as_slice);
            item_row(i, topics, with_branch, notes.get(&i.id))
        })
        .collect();
    table("items", &heads, &rows)
}

/// Item `i` in a table of items: under its title, what it waits on, what came
/// back from its review, `note`, its due date and who holds it.
fn item_row(i: &Item, topics: &[String], with_branch: bool, note: Option<&String>) -> String {
    let closed = if i.status.is_closed() {
        " class=\"closed\""
    } else {
        ""
    };
    let mut c = format!(
        "<tr{closed}><td class=\"num\">{}</td><td>P{}</td><td>{}</td><td>{}</td>\
         <td><a href=\"/item/{}\">{}</a>",
        item_link(i.id),
        i.priority,
        kind_badge(i.kind),
        status_badge(i.status),
        i.id,
        esc(&i.title)
    );
    let waits = i.blocked_reason.as_deref().map(|r| {
        if i.status == Status::AwaitingOwner {
            tf("asks the owner: {}", &[&esc(r)])
        } else {
            tf("waiting on: {}", &[&esc(r)])
        }
    });
    let reviewed = i.review_note.as_deref().map(|n| {
        if i.status == Status::Discarded {
            tf("why discarded: {}", &[&esc(n)])
        } else {
            tf("returned from review: {}", &[&esc(n)])
        }
    });
    let due = due_text(i)
        .filter(|_| !i.status.is_closed())
        .map(|due| tf("due: {}", &[&due]));
    let holder = i
        .claimed_by
        .as_deref()
        .map(|by| tf("claimed by {}", &[&esc(by)]));
    for under in [waits, reviewed, note.cloned(), due, holder]
        .into_iter()
        .flatten()
    {
        let _ = write!(c, "<div class=\"note\">{under}</div>");
    }
    if i.archived {
        let _ = write!(c, " <span class=\"badge\">{}</span>", t("archived"));
    }
    c.push_str("</td><td>");
    for topic in topics {
        c.push_str(&tag_link(topic));
        c.push(' ');
    }
    c.push_str("</td>");
    if with_branch {
        let _ = write!(
            c,
            "<td>{}</td>",
            esc(i.origin_branch.as_deref().unwrap_or(""))
        );
    }
    let _ = write!(
        c,
        "<td class=\"when\">{}</td></tr>",
        esc(&render::time(&i.updated_at))
    );
    c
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
            s.start_item(id, &holder).unwrap();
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

//! The listings of items: `ls`, the to-do list and what `todo` shows before
//! it.

use std::collections::BTreeMap;

use rusqlite::types::Value;
use rusqlite::{Connection, params};

use super::Store;
use super::focus::focus_of;
use super::items::{ITEM_COLUMNS, get_item, item_from_row};
use super::status::waits_on;
use crate::Result;
use crate::model::{Item, ItemFilter, Status, Waiting};

/// Most urgent first (#178): by priority; inside one, bugs, then debts,
/// then tasks, then the rest (`Kind::rank`); then the oldest.
pub(super) const ORDER: &str = "ORDER BY i.priority, \
     CASE i.kind WHEN 'bug' THEN 0 WHEN 'debt' THEN 1 WHEN 'task' THEN 2 ELSE 3 END, \
     i.created_at, i.id";

/// The to-do list as `todo` shows it ([`Store::todo_view`]).
#[derive(Debug, Clone, Default)]
pub struct TodoView {
    pub items: Vec<Item>,
    /// The worktree's focus, when it filtered the list.
    pub focus: Vec<String>,
    /// To-do items the focus left out.
    pub outside: usize,
}

impl Store {
    pub fn list_items(&self, filter: &ItemFilter) -> Result<Vec<Item>> {
        let mut clauses: Vec<String> = Vec::new();
        let mut values: Vec<Value> = Vec::new();
        let placeholders = |vals: Vec<String>, values: &mut Vec<Value>| -> String {
            let start = values.len();
            values.extend(vals.into_iter().map(Value::Text));
            (start + 1..=values.len())
                .map(|n| format!("?{n}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if filter.statuses.is_empty() {
            clauses.push("i.status NOT IN ('done','discarded')".into());
        } else {
            let p = placeholders(
                filter
                    .statuses
                    .iter()
                    .map(|s| s.as_str().to_owned())
                    .collect(),
                &mut values,
            );
            clauses.push(format!("i.status IN ({p})"));
        }
        if !filter.kinds.is_empty() {
            let p = placeholders(
                filter.kinds.iter().map(|k| k.as_str().to_owned()).collect(),
                &mut values,
            );
            clauses.push(format!("i.kind IN ({p})"));
        }
        if !filter.tags.is_empty() {
            clauses.push(self.tag_clause(&filter.tags, filter.all_tags, &mut values)?);
        }
        if !filter.include_archived {
            clauses.push("i.archived = 0".into());
        }
        let sql = format!(
            "SELECT {ITEM_COLUMNS} FROM items i WHERE {} {ORDER}",
            clauses.join(" AND ")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), item_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// SQL condition on item `i` for a tag filter, its values appended to
    /// `values`: tagged with any of `tags`, or with every one of them if `all`.
    /// Each tag as [`Store::filter_tag`] reads it (an unknown word is
    /// refused); two spellings of one topic count once.
    pub(super) fn tag_clause(
        &self,
        tags: &[String],
        all: bool,
        values: &mut Vec<Value>,
    ) -> Result<String> {
        let mut names = std::collections::BTreeSet::new();
        for tag in tags {
            names.insert(self.filter_tag(tag)?);
        }
        let wanted = names.len();
        let first = values.len() + 1;
        values.extend(names.into_iter().map(Value::Text));
        let p = (first..=values.len())
            .map(|n| format!("?{n}"))
            .collect::<Vec<_>>()
            .join(", ");
        Ok(if all {
            format!(
                "(SELECT COUNT(DISTINCT t.name) FROM tags t \
                 WHERE t.item_id = i.id AND t.name IN ({p})) = {wanted}"
            )
        } else {
            format!("EXISTS (SELECT 1 FROM tags t WHERE t.item_id = i.id AND t.name IN ({p}))")
        })
    }

    /// Tags of every item that has any, by item id, each list sorted.
    pub fn tags_by_item(&self) -> Result<BTreeMap<i64, Vec<String>>> {
        tags_by_item(&self.conn)
    }

    /// The to-do list: what can be started now, the open tasks, debts and
    /// bugs with no open blocker and no open child. Items in progress are
    /// left out: they are started already, and every place that shows the
    /// list shows them in a section of their own (#233).
    pub fn todo(&self) -> Result<Vec<Item>> {
        todo_items(&self.conn)
    }

    /// The tag a filter by `raw` looks for, the same in `ls`, `search`,
    /// `todo` and the web (#259): the topic of a name, alias or another
    /// spelling of a name (plural, accents), or a tag stored outside the
    /// topics (from before them) as written. Any other word is refused,
    /// naming the nearest topics.
    pub fn filter_tag(&self, raw: &str) -> Result<String> {
        crate::topics::resolve_filter(&self.conn, raw)
    }

    /// `items` with any of the topics `tags` (every one with `all`), each
    /// as [`Store::filter_tag`] reads it. No tags: all of them.
    pub fn with_topics(&self, items: Vec<Item>, tags: &[String], all: bool) -> Result<Vec<Item>> {
        with_topics_of(&self.conn, items, tags, all)
    }

    /// The to-do list as `todo` shows it (#167): with `tags`, the items with
    /// any of them (every one with `all_tags`); without, the items of this
    /// worktree's focus ([`Store::focus`]) unless `all_topics`.
    pub fn todo_view(&self, tags: &[String], all_tags: bool, all_topics: bool) -> Result<TodoView> {
        todo_view_of(
            &self.conn,
            self.actor.worktree.as_deref(),
            tags,
            all_tags,
            all_topics,
        )
    }

    /// What `todo` shows before the to-do list (#591), in this order: work
    /// in progress, in review, waiting on the owner, waiting on something
    /// outside; only the statuses that have items. `tags` as `todo` takes
    /// them; the focus does not apply: what is started is shown wherever
    /// it is.
    pub fn work_sections(
        &self,
        tags: &[String],
        all_tags: bool,
    ) -> Result<Vec<(Status, Vec<Item>)>> {
        let mut out = Vec::new();
        for status in [
            Status::InProgress,
            Status::Review,
            Status::AwaitingOwner,
            Status::Blocked,
        ] {
            let items = self.list_items(&ItemFilter {
                statuses: vec![status],
                ..ItemFilter::default()
            })?;
            let items = self.with_topics(items, tags, all_tags)?;
            if !items.is_empty() {
                out.push((status, items));
            }
        }
        Ok(out)
    }

    /// The open tasks, debts and bugs left out of [`Store::todo`] because
    /// they wait on another item: an open blocker or an open child (#120).
    /// Most urgent first, then oldest, like the to-do list. Items in
    /// progress are left out: they are listed as such everywhere.
    pub fn waiting_on_items(&self) -> Result<Vec<Waiting>> {
        let sql = format!(
            "SELECT {ITEM_COLUMNS} FROM items i
              WHERE i.kind IN ('task','debt','bug')
                AND i.status = 'open'
                AND i.archived = 0
                AND i.id NOT IN (SELECT id FROM todo)
             {ORDER}"
        );
        let items = {
            let mut stmt = self.conn.prepare(&sql)?;
            stmt.query_map([], item_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        items
            .into_iter()
            .map(|item| {
                let (blockers, children) = waits_on(&self.conn, item.id)?;
                Ok(Waiting {
                    blockers,
                    children,
                    item,
                })
            })
            .collect()
    }

    /// The items that entered one of `topics` (names as stored) in the
    /// events after `after` up to `upto`, created in it or tagged later,
    /// and are still in it: each once, in order, with the event it entered
    /// by (#497). In a session, what this conversation tagged itself is
    /// left out; its subagents' and other sessions' come.
    pub fn entered_topics(
        &self,
        topics: &[String],
        after: i64,
        upto: i64,
    ) -> Result<Vec<(i64, Item)>> {
        let found: Vec<(i64, i64, String)> = self
            .conn
            .prepare(
                "SELECT e.id, t.item_id, t.name
                   FROM events e JOIN tags t ON e.target_id = t.item_id || ':' || t.name
                  WHERE e.id > ?1 AND e.id <= ?2
                    AND e.target_type = 'tag' AND e.action = 'create'
                    AND e.reverted_at IS NULL
                    AND NOT (?3 IS NOT NULL AND e.session_id IS ?3 AND e.agent IS ?4)
                  ORDER BY e.id",
            )?
            .query_map(
                params![after, upto, self.actor.session_id, self.actor.agent],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?
            .collect::<rusqlite::Result<_>>()?;
        let mut entered: Vec<(i64, Item)> = Vec::new();
        for (event, id, topic) in found {
            if topics.contains(&topic) && entered.iter().all(|(_, i)| i.id != id) {
                entered.push((event, get_item(&self.conn, id)?));
            }
        }
        Ok(entered)
    }
}

/// [`Store::tags_by_item`] on `conn`.
fn tags_by_item(conn: &Connection) -> Result<BTreeMap<i64, Vec<String>>> {
    let mut out: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    let mut stmt = conn.prepare("SELECT item_id, name FROM tags ORDER BY item_id, name")?;
    for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
        let (id, name): (i64, String) = row?;
        out.entry(id).or_default().push(name);
    }
    Ok(out)
}

/// [`Store::todo`] on `conn`.
fn todo_items(conn: &Connection) -> Result<Vec<Item>> {
    let sql = format!("SELECT {ITEM_COLUMNS} FROM todo i WHERE i.status = 'open' {ORDER}");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], item_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// [`Store::with_topics`] on `conn`.
pub(super) fn with_topics_of(
    conn: &Connection,
    items: Vec<Item>,
    tags: &[String],
    all: bool,
) -> Result<Vec<Item>> {
    if tags.is_empty() {
        return Ok(items);
    }
    let want: Vec<String> = tags
        .iter()
        .map(|t| crate::topics::resolve_filter(conn, t))
        .collect::<Result<_>>()?;
    let by_item = tags_by_item(conn)?;
    Ok(items
        .into_iter()
        .filter(|i| {
            let has = by_item.get(&i.id).map_or(&[][..], Vec::as_slice);
            if all {
                want.iter().all(|w| has.contains(w))
            } else {
                want.iter().any(|w| has.contains(w))
            }
        })
        .collect())
}

/// [`Store::todo_view`] on `conn`, with the focus of the worktree whose
/// root is `worktree`: on the store's connection to show it, in a write's
/// transaction to start its first item ([`Store::start_next`]).
pub(super) fn todo_view_of(
    conn: &Connection,
    worktree: Option<&str>,
    tags: &[String],
    all_tags: bool,
    all_topics: bool,
) -> Result<TodoView> {
    let todo = todo_items(conn)?;
    if !tags.is_empty() {
        return Ok(TodoView {
            items: with_topics_of(conn, todo, tags, all_tags)?,
            focus: Vec::new(),
            outside: 0,
        });
    }
    let focus = if all_topics {
        Vec::new()
    } else {
        focus_of(conn, worktree)?
    };
    let total = todo.len();
    let items = with_topics_of(conn, todo, &focus, false)?;
    let outside = total - items.len();
    Ok(TodoView {
        items,
        focus,
        outside,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, NewItem, RefKind};
    use crate::store::Actor;

    /// #816: what a listing costs goes with the items' own events, not with
    /// how many branches are active. Counted in SQLite's steps, not in time,
    /// so a loaded machine changes nothing.
    #[test]
    fn many_active_branches_do_not_slow_a_listing() {
        const ITEMS: usize = 120;
        const BRANCHES: usize = 100;
        let mut s = Store::open_in_memory(Actor {
            session_id: None,
            agent: None,
            branch: Some("main".into()),
            worktree: Some("/repo".into()),
        })
        .unwrap();
        s.set_base_branch("main").unwrap();
        let ids: Vec<i64> = (0..ITEMS)
            .map(|n| {
                s.create_item(NewItem::new(Kind::Task, format!("Piece {n}")))
                    .unwrap()
            })
            .collect();
        // One item each: by a reference (`id:...`) or by a field.
        for (n, &id) in ids.iter().enumerate().take(BRANCHES) {
            let branch = format!("work-{n:03}");
            s.set_location(Some(branch.clone()), Some(format!("/wt/{branch}")));
            if n % 2 == 0 {
                s.add_ref(id, RefKind::File, "src/parser.rs").unwrap();
            } else {
                s.set_status(id, Status::Blocked, Some("the vendor"))
                    .unwrap();
            }
        }
        s.set_location(Some("main".into()), Some("/repo".into()));

        // An id that begins another (1 and 10) does not take its marks.
        let marks: Vec<Vec<String>> = ids
            .iter()
            .map(|&id| s.get_item(id).unwrap().pending_on)
            .collect();
        for (n, on) in marks.iter().enumerate() {
            let expected: Vec<String> = (n < BRANCHES)
                .then(|| format!("work-{n:03}"))
                .into_iter()
                .collect();
            assert_eq!(*on, expected, "item {}", ids[n]);
        }

        let steps = |s: &Store| {
            let mut stmt = s
                .conn
                .prepare(&format!("SELECT {ITEM_COLUMNS} FROM items i"))
                .unwrap();
            let listed = stmt.query_map([], item_from_row).unwrap().count();
            assert_eq!(listed, ITEMS);
            stmt.get_status(rusqlite::StatementStatus::VmStep)
        };
        let many = steps(&s);
        s.conn.execute("DELETE FROM branches", []).unwrap();
        let none = steps(&s);
        assert!(many < none * 2, "{many} steps, {none} without branches");
    }
}

//! The single write path. Each public write is one `BEGIN IMMEDIATE`
//! transaction that validates, writes and records events.

use std::path::Path;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row, ToSql, TransactionBehavior, params};

use crate::model::{
    Event, Item, ItemDetail, ItemFilter, ItemPatch, LinkInfo, LinkKind, NewItem, RefKind,
    SearchHit, Status,
};
use crate::search::{fts_query, search_text};
use crate::{Error, Result, db};

/// SQL expression for "now" in the stored format.
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";

const ITEM_COLUMNS: &str = "i.id, i.kind, i.title, i.body, i.status, i.blocked_reason, \
    i.priority, i.parent_id, i.archived, i.permanent, i.origin_branch, i.claimed_by, \
    i.claimed_at, i.created_at, i.updated_at, i.closed_at";

const ORDER: &str = "ORDER BY i.priority, i.created_at, i.id";

/// Who is writing: recorded on every event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Actor {
    /// Row in `sessions` (agent sessions; `None` for plain CLI use).
    pub session_id: Option<i64>,
    /// Git branch the write is made on.
    pub branch: Option<String>,
    /// Worktree root, recorded when a new branch is first seen.
    pub worktree: Option<String>,
}

pub struct Store {
    conn: Connection,
    actor: Actor,
    base_branch: Option<String>,
}

/// Write access inside one transaction.
struct Writer<'a> {
    conn: &'a Connection,
    actor: &'a Actor,
}

impl Store {
    /// Opens (creating if needed) the database at `path` and migrates it.
    pub fn open(path: &Path, actor: Actor) -> Result<Self> {
        Self::from_connection(db::open(path)?, actor)
    }

    pub fn open_in_memory(actor: Actor) -> Result<Self> {
        Self::from_connection(db::open_in_memory()?, actor)
    }

    fn from_connection(conn: Connection, actor: Actor) -> Result<Self> {
        let base_branch = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'base_branch'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(Self {
            conn,
            actor,
            base_branch,
        })
    }

    /// Read-only inspection (tests, diagnostics). Writes must go through `Store`.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    pub fn base_branch(&self) -> Option<&str> {
        self.base_branch.as_deref()
    }

    /// Recomputes every search column and rebuilds the FTS indexes.
    /// Happens on its own when the normalization version changes; this
    /// forces it (repair).
    pub fn reindex(&mut self) -> Result<()> {
        crate::search::reindex(&mut self.conn)
    }

    /// Branch whose writes are definitive (see docs/DESIGN.md §5).
    pub fn set_base_branch(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::invalid("base branch name is empty"));
        }
        let old = self.base_branch.clone();
        if old.as_deref() == Some(name) {
            return Ok(());
        }
        // Not `write`: that would register the branch as pending before it
        // becomes the base.
        self.write_with(false, |w| {
            w.conn.execute(
                "INSERT INTO meta(key, value) VALUES ('base_branch', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [name],
            )?;
            // The base is never pending.
            w.conn
                .execute("DELETE FROM branches WHERE name = ?1", [name])?;
            w.event(
                "branch",
                name,
                "update",
                Some("base"),
                old.as_deref(),
                Some(name),
            )
        })?;
        self.base_branch = Some(name.to_owned());
        Ok(())
    }

    fn write<T>(&mut self, f: impl FnOnce(&Writer<'_>) -> Result<T>) -> Result<T> {
        self.write_with(true, f)
    }

    /// One transaction. With `register_branch`, a non-base branch the actor
    /// writes on is recorded in `branches` (its writes are pending).
    fn write_with<T>(
        &mut self,
        register_branch: bool,
        f: impl FnOnce(&Writer<'_>) -> Result<T>,
    ) -> Result<T> {
        let Store {
            conn,
            actor,
            base_branch,
        } = self;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if register_branch
            && let Some(b) = actor.branch.as_deref()
            && Some(b) != base_branch.as_deref()
        {
            tx.execute(
                "INSERT OR IGNORE INTO branches(name, worktree) VALUES (?1, ?2)",
                params![b, actor.worktree],
            )?;
        }
        let out = f(&Writer {
            conn: &tx,
            actor: &*actor,
        })?;
        tx.commit()?;
        Ok(out)
    }

    // ---------------------------------------------------------------- writes

    pub fn create_item(&mut self, new: NewItem) -> Result<i64> {
        let title = clean_title(&new.title)?;
        check_priority(new.priority)?;
        let body = clean_opt(new.body.as_deref());
        self.write(|w| {
            if let Some(p) = new.parent_id {
                let parent = get_item(w.conn, p)?;
                if parent.status.is_closed() {
                    return Err(Error::invalid(format!(
                        "parent item {p} is {}",
                        parent.status
                    )));
                }
            }
            w.conn.execute(
                "INSERT INTO items(kind, title, body, priority, parent_id, permanent,
                                   origin_branch, search_title, search_body)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    new.kind,
                    title,
                    body,
                    new.priority,
                    new.parent_id,
                    new.permanent,
                    w.actor.branch,
                    search_text(title),
                    body.map(search_text),
                ],
            )?;
            let id = w.conn.last_insert_rowid();
            w.event("item", &id.to_string(), "create", None, None, Some(title))?;
            for (kind, value) in &new.refs {
                w.add_ref(id, *kind, value)?;
            }
            for tag in &new.tags {
                w.add_tag(id, tag)?;
            }
            Ok(id)
        })
    }

    /// Applies the fields set in `patch`. Returns `false` when nothing changed.
    pub fn update_item(&mut self, id: i64, patch: ItemPatch) -> Result<bool> {
        let title = patch.title.as_deref().map(clean_title).transpose()?;
        if let Some(p) = patch.priority {
            check_priority(p)?;
        }
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let mut changed = false;

            if let Some(kind) = patch.kind
                && kind != cur.kind
            {
                w.set_field(
                    id,
                    "kind",
                    &kind,
                    Some(cur.kind.as_str()),
                    Some(kind.as_str()),
                )?;
                changed = true;
            }
            if let Some(title) = title
                && title != cur.title
            {
                w.set_field(id, "title", &title, Some(&cur.title), Some(title))?;
                w.conn.execute(
                    "UPDATE items SET search_title = ?1 WHERE id = ?2",
                    params![search_text(title), id],
                )?;
                changed = true;
            }
            if let Some(body) = &patch.body {
                let body = clean_opt(body.as_deref());
                if body != cur.body.as_deref() {
                    w.set_field(id, "body", &body, cur.body.as_deref(), body)?;
                    w.conn.execute(
                        "UPDATE items SET search_body = ?1 WHERE id = ?2",
                        params![body.map(search_text), id],
                    )?;
                    changed = true;
                }
            }
            if let Some(p) = patch.priority
                && p != cur.priority
            {
                let (old, new) = (cur.priority.to_string(), p.to_string());
                w.set_field(id, "priority", &p, Some(&old), Some(&new))?;
                changed = true;
            }
            if let Some(parent) = patch.parent_id
                && parent != cur.parent_id
            {
                if let Some(p) = parent {
                    get_item(w.conn, p)?;
                    if parent_cycle(w.conn, id, p)? {
                        return Err(Error::invalid(format!(
                            "item {p} is {id} or a descendant of it: parent cycle"
                        )));
                    }
                }
                let (old, new) = (
                    cur.parent_id.map(|x| x.to_string()),
                    parent.map(|x| x.to_string()),
                );
                w.set_field(id, "parent_id", &parent, old.as_deref(), new.as_deref())?;
                changed = true;
            }
            if let Some(perm) = patch.permanent
                && perm != cur.permanent
            {
                w.set_field(
                    id,
                    "permanent",
                    &perm,
                    Some(flag(cur.permanent)),
                    Some(flag(perm)),
                )?;
                changed = true;
            }
            if changed {
                w.touch(id)?;
            }
            Ok(changed)
        })
    }

    /// Changes the status. `blocked` requires a reason; any other status
    /// refuses one. Closing releases a claim; reopening unarchives.
    pub fn set_status(&mut self, id: i64, status: Status, reason: Option<&str>) -> Result<()> {
        let reason = clean_opt(reason);
        match (status, reason) {
            (Status::Blocked, None) => {
                return Err(Error::invalid(
                    "status blocked requires a reason (what it is waiting on); \
                     blocking by another item is a `blocks` link",
                ));
            }
            (s, Some(_)) if s != Status::Blocked => {
                return Err(Error::invalid(
                    "a reason is only accepted with status blocked",
                ));
            }
            _ => {}
        }
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            if cur.status == status && cur.blocked_reason.as_deref() == reason {
                return Err(Error::invalid(format!("item {id} is already {status}")));
            }
            let closed_at = match (cur.status.is_closed(), status.is_closed()) {
                (true, true) => "closed_at",
                (false, true) => NOW,
                (_, false) => "NULL",
            };
            let release = status.is_closed() && cur.claimed_by.is_some();
            let unarchive = !status.is_closed() && cur.archived;
            let mut sql = format!(
                "UPDATE items SET status = ?1, blocked_reason = ?2, closed_at = {closed_at}, \
                 updated_at = {NOW}"
            );
            if release {
                sql.push_str(", claimed_by = NULL, claimed_at = NULL");
            }
            if unarchive {
                sql.push_str(", archived = 0");
            }
            sql.push_str(" WHERE id = ?3");
            w.conn.execute(&sql, params![status, reason, id])?;

            let sid = id.to_string();
            if cur.status != status {
                w.event(
                    "item",
                    &sid,
                    "update",
                    Some("status"),
                    Some(cur.status.as_str()),
                    Some(status.as_str()),
                )?;
            }
            if cur.blocked_reason.as_deref() != reason {
                w.event(
                    "item",
                    &sid,
                    "update",
                    Some("blocked_reason"),
                    cur.blocked_reason.as_deref(),
                    reason,
                )?;
            }
            if release {
                w.event(
                    "item",
                    &sid,
                    "update",
                    Some("claimed_by"),
                    cur.claimed_by.as_deref(),
                    None,
                )?;
            }
            if unarchive {
                w.event(
                    "item",
                    &sid,
                    "update",
                    Some("archived"),
                    Some("1"),
                    Some("0"),
                )?;
            }
            Ok(())
        })
    }

    /// Archives a closed item (hides it from default listings).
    pub fn archive(&mut self, id: i64) -> Result<()> {
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            if cur.archived {
                return Err(Error::invalid(format!("item {id} is already archived")));
            }
            if !cur.status.is_closed() {
                return Err(Error::invalid(format!(
                    "item {id} is {}: only done or discarded items can be archived",
                    cur.status
                )));
            }
            w.set_field(id, "archived", &true, Some("0"), Some("1"))?;
            w.touch(id)
        })
    }

    /// `src <kind> dst`. Refuses a `blocks` link that would close a cycle.
    pub fn link(&mut self, src: i64, kind: LinkKind, dst: i64) -> Result<()> {
        if src == dst {
            return Err(Error::invalid("an item cannot be linked to itself"));
        }
        self.write(|w| {
            get_item(w.conn, src)?;
            get_item(w.conn, dst)?;
            if kind == LinkKind::Blocks && blocks_cycle(w.conn, src, dst)? {
                return Err(Error::invalid(format!(
                    "{dst} already blocks {src} (directly or transitively): cycle"
                )));
            }
            let n = w.conn.execute(
                "INSERT OR IGNORE INTO links(src_id, dst_id, kind) VALUES (?1, ?2, ?3)",
                params![src, dst, kind],
            )?;
            if n == 0 {
                return Err(Error::invalid(format!(
                    "link {src} {kind} {dst} already exists"
                )));
            }
            w.event("link", &link_id(src, kind, dst), "create", None, None, None)
        })
    }

    pub fn unlink(&mut self, src: i64, kind: LinkKind, dst: i64) -> Result<()> {
        self.write(|w| {
            let n = w.conn.execute(
                "DELETE FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = ?3",
                params![src, dst, kind],
            )?;
            if n == 0 {
                return Err(Error::invalid(format!(
                    "link {src} {kind} {dst} does not exist"
                )));
            }
            w.event("link", &link_id(src, kind, dst), "delete", None, None, None)
        })
    }

    /// Atomically reserves an open item for `by` (an agent/session name).
    /// Claiming again by the same holder is a no-op.
    pub fn claim(&mut self, id: i64, by: &str) -> Result<()> {
        let by = by.trim();
        if by.is_empty() {
            return Err(Error::invalid("claim holder is empty"));
        }
        self.write(|w| {
            let n = w.conn.execute(
                &format!(
                    "UPDATE items SET claimed_by = ?1, claimed_at = {NOW}, updated_at = {NOW}
                     WHERE id = ?2 AND claimed_by IS NULL
                       AND status NOT IN ('done','discarded')"
                ),
                params![by, id],
            )?;
            if n == 1 {
                return w.event(
                    "item",
                    &id.to_string(),
                    "update",
                    Some("claimed_by"),
                    None,
                    Some(by),
                );
            }
            let cur = get_item(w.conn, id)?;
            match cur.claimed_by.as_deref() {
                Some(holder) if holder == by => Ok(()),
                Some(holder) => Err(Error::invalid(format!("item {id} is claimed by {holder}"))),
                None => Err(Error::invalid(format!("item {id} is {}", cur.status))),
            }
        })
    }

    /// Releases a claim. With `by`, only that holder's claim is released.
    pub fn release(&mut self, id: i64, by: Option<&str>) -> Result<()> {
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let Some(holder) = cur.claimed_by.as_deref() else {
                return Err(Error::invalid(format!("item {id} is not claimed")));
            };
            if let Some(by) = by
                && by.trim() != holder
            {
                return Err(Error::invalid(format!(
                    "item {id} is claimed by {holder}, not {by}"
                )));
            }
            w.conn.execute(
                &format!(
                    "UPDATE items SET claimed_by = NULL, claimed_at = NULL, updated_at = {NOW}
                     WHERE id = ?1"
                ),
                [id],
            )?;
            w.event(
                "item",
                &id.to_string(),
                "update",
                Some("claimed_by"),
                Some(holder),
                None,
            )
        })
    }

    pub fn add_ref(&mut self, id: i64, kind: RefKind, value: &str) -> Result<()> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.add_ref(id, kind, value)
        })
    }

    pub fn add_tag(&mut self, id: i64, tag: &str) -> Result<()> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.add_tag(id, tag)
        })
    }

    // ----------------------------------------------------------------- reads

    pub fn get_item(&self, id: i64) -> Result<Item> {
        get_item(&self.conn, id)
    }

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
        if let Some(tag) = &filter.tag {
            let p = placeholders(vec![tag.trim().to_owned()], &mut values);
            clauses.push(format!(
                "EXISTS (SELECT 1 FROM tags t WHERE t.item_id = i.id AND t.name = {p})"
            ));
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

    /// Actionable items with no open blocker and no open child.
    pub fn ready(&self) -> Result<Vec<Item>> {
        let sql = format!("SELECT {ITEM_COLUMNS} FROM ready i {ORDER}");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], item_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn show(&self, id: i64) -> Result<ItemDetail> {
        let item = get_item(&self.conn, id)?;

        let children = {
            let sql = format!("SELECT {ITEM_COLUMNS} FROM items i WHERE i.parent_id = ?1 {ORDER}");
            let mut stmt = self.conn.prepare(&sql)?;
            stmt.query_map([id], item_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let links = {
            let mut stmt = self.conn.prepare(
                "SELECT l.kind, 1, l.dst_id, i.title, i.status
                   FROM links l JOIN items i ON i.id = l.dst_id WHERE l.src_id = ?1
                 UNION ALL
                 SELECT l.kind, 0, l.src_id, i.title, i.status
                   FROM links l JOIN items i ON i.id = l.src_id WHERE l.dst_id = ?1
                 ORDER BY 1, 3",
            )?;
            stmt.query_map([id], |r| {
                Ok(LinkInfo {
                    kind: r.get(0)?,
                    outgoing: r.get(1)?,
                    other_id: r.get(2)?,
                    other_title: r.get(3)?,
                    other_status: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let refs = {
            let mut stmt = self
                .conn
                .prepare("SELECT kind, value FROM refs WHERE item_id = ?1 ORDER BY kind, value")?;
            stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let tags = {
            let mut stmt = self
                .conn
                .prepare("SELECT name FROM tags WHERE item_id = ?1 ORDER BY name")?;
            stmt.query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        Ok(ItemDetail {
            item,
            children,
            links,
            refs,
            tags,
            events: self.item_events(id)?,
        })
    }

    /// Events about the item and its links, refs and tags, oldest first.
    pub fn item_events(&self, id: i64) -> Result<Vec<Event>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, target_type, target_id, action, field, old_value, new_value,
                    session_id, branch, at, reverted_at
               FROM events
              WHERE (target_type = 'item' AND target_id = ?1)
                 OR (target_type IN ('ref','tag') AND target_id LIKE ?1 || ':%')
                 OR (target_type = 'link'
                     AND (target_id LIKE ?1 || ':%' OR target_id LIKE '%:' || ?1 || ':%'))
              ORDER BY id",
        )?;
        let rows = stmt.query_map([id.to_string()], |r| {
            Ok(Event {
                id: r.get(0)?,
                target_type: r.get(1)?,
                target_id: r.get(2)?,
                action: r.get(3)?,
                field: r.get(4)?,
                old_value: r.get(5)?,
                new_value: r.get(6)?,
                session_id: r.get(7)?,
                branch: r.get(8)?,
                at: r.get(9)?,
                reverted_at: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Full-text search over title and body, most relevant first.
    /// Includes closed and archived items.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let Some(q) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let sql = format!(
            "SELECT {ITEM_COLUMNS}, bm25(items_fts, 10.0, 1.0) AS rank
               FROM items_fts JOIN items i ON i.id = items_fts.rowid
              WHERE items_fts MATCH ?1
              ORDER BY rank, i.id
              LIMIT ?2"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![q, limit as i64], |r| {
            Ok(SearchHit {
                item: item_from_row(r)?,
                score: -r.get::<_, f64>(16)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

impl Writer<'_> {
    fn event(
        &self,
        target_type: &str,
        target_id: &str,
        action: &str,
        field: Option<&str>,
        old: Option<&str>,
        new: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO events(target_type, target_id, action, field, old_value, new_value,
                                session_id, branch)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                target_type,
                target_id,
                action,
                field,
                old,
                new,
                self.actor.session_id,
                self.actor.branch
            ],
        )?;
        Ok(())
    }

    /// `field` must be a fixed column name, never user input.
    fn set_field(
        &self,
        id: i64,
        field: &'static str,
        value: &dyn ToSql,
        old: Option<&str>,
        new: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE items SET {field} = ?1 WHERE id = ?2"),
            params![value, id],
        )?;
        self.event("item", &id.to_string(), "update", Some(field), old, new)
    }

    fn touch(&self, id: i64) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE items SET updated_at = {NOW} WHERE id = ?1"),
            [id],
        )?;
        Ok(())
    }

    fn add_ref(&self, id: i64, kind: RefKind, value: &str) -> Result<()> {
        let value = value.trim();
        if value.is_empty() {
            return Err(Error::invalid("reference value is empty"));
        }
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO refs(item_id, kind, value) VALUES (?1, ?2, ?3)",
            params![id, kind, value],
        )?;
        if n == 1 {
            self.event(
                "ref",
                &format!("{id}:{kind}:{value}"),
                "create",
                None,
                None,
                Some(value),
            )?;
        }
        Ok(())
    }

    fn add_tag(&self, id: i64, tag: &str) -> Result<()> {
        let tag = tag.trim();
        if tag.is_empty() {
            return Err(Error::invalid("tag is empty"));
        }
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO tags(item_id, name) VALUES (?1, ?2)",
            params![id, tag],
        )?;
        if n == 1 {
            self.event(
                "tag",
                &format!("{id}:{tag}"),
                "create",
                None,
                None,
                Some(tag),
            )?;
        }
        Ok(())
    }
}

fn get_item(conn: &Connection, id: i64) -> Result<Item> {
    conn.query_row(
        &format!("SELECT {ITEM_COLUMNS} FROM items i WHERE i.id = ?1"),
        [id],
        item_from_row,
    )
    .optional()?
    .ok_or(Error::NotFound(id))
}

fn item_from_row(r: &Row<'_>) -> rusqlite::Result<Item> {
    Ok(Item {
        id: r.get(0)?,
        kind: r.get(1)?,
        title: r.get(2)?,
        body: r.get(3)?,
        status: r.get(4)?,
        blocked_reason: r.get(5)?,
        priority: r.get(6)?,
        parent_id: r.get(7)?,
        archived: r.get(8)?,
        permanent: r.get(9)?,
        origin_branch: r.get(10)?,
        claimed_by: r.get(11)?,
        claimed_at: r.get(12)?,
        created_at: r.get(13)?,
        updated_at: r.get(14)?,
        closed_at: r.get(15)?,
    })
}

/// Would `src blocks dst` close a cycle? True when `src` is reachable from
/// `dst` through existing `blocks` links. (SQLite does not allow `WITH`
/// inside triggers, so this check lives here.)
fn blocks_cycle(conn: &Connection, src: i64, dst: i64) -> Result<bool> {
    Ok(conn.query_row(
        "WITH RECURSIVE down(id) AS (
             SELECT ?1
             UNION
             SELECT l.dst_id FROM links l JOIN down d ON l.src_id = d.id
              WHERE l.kind = 'blocks')
         SELECT EXISTS (SELECT 1 FROM down WHERE id = ?2)",
        params![dst, src],
        |r| r.get(0),
    )?)
}

/// Would making `parent` the parent of `id` close a cycle? True when `id`
/// is `parent` or one of its ancestors.
fn parent_cycle(conn: &Connection, id: i64, parent: i64) -> Result<bool> {
    Ok(conn.query_row(
        "WITH RECURSIVE up(id) AS (
             SELECT ?1
             UNION
             SELECT i.parent_id FROM items i JOIN up ON i.id = up.id
              WHERE i.parent_id IS NOT NULL)
         SELECT EXISTS (SELECT 1 FROM up WHERE id = ?2)",
        params![parent, id],
        |r| r.get(0),
    )?)
}

fn link_id(src: i64, kind: LinkKind, dst: i64) -> String {
    format!("{src}:{dst}:{kind}")
}

fn clean_title(title: &str) -> Result<&str> {
    let t = title.trim();
    if t.is_empty() {
        Err(Error::invalid("title is empty"))
    } else {
        Ok(t)
    }
}

fn clean_opt(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

fn check_priority(p: u8) -> Result<()> {
    if p > 4 {
        Err(Error::invalid(format!(
            "priority {p} is out of range 0..=4"
        )))
    } else {
        Ok(())
    }
}

fn flag(b: bool) -> &'static str {
    if b { "1" } else { "0" }
}

//! An item: creating it, changing its fields, references and tags, and reading
//! it back.

use rusqlite::{Connection, OptionalExtension, Row, ToSql, params};

use super::links::check_reparent;
use super::lists::ORDER;
use super::{NOW, Store, Writer, flag};
use crate::model::{
    Choice, Event, Item, ItemDetail, ItemPatch, Kind, LinkInfo, NewItem, RefKind, Status,
};
use crate::search::{search_body, search_text};
use crate::{Error, Result, secrets};

/// The columns [`item_from_row`] reads. The one before the last lists
/// the active branches that wrote to the item (`Item::pending_on`, #148):
/// never the base branch, and none while the base is unknown (`nullif`
/// makes the comparison NULL for both). It goes from the item's own events
/// to their branches, never from every active branch to its events (#816:
/// with 85 active, `nomd ls` ran for over a minute): `CROSS JOIN` keeps
/// SQLite to that order, and the tags and references (`id:...`) come by
/// range (`;` follows `:`), since a `LIKE` on an expression uses no index.
/// The last one is `Item::unapproved`
/// (#619): the status of the write that gave the item the resolution it
/// has. A branch discard may put back the resolution and keep the status,
/// changed elsewhere, or the reverse, so the status events alone do not
/// tell. A write records its resolution (`r`) right after its status (`s`),
/// before the next status event (`until`), and only when it changed: one
/// that kept the text stands by its status event. It counts while not
/// reverted and with the text the item has now, that of the last event
/// (`c`). What a discard itself writes (`branch::DISCARD`) puts text back
/// and submits or finishes nothing.
pub(crate) const ITEM_COLUMNS: &str = "i.id, i.kind, i.title, i.body, i.status, i.blocked_reason, \
    i.priority, i.parent_id, i.archived, i.permanent, i.origin_branch, i.claimed_by, \
    i.claimed_at, i.created_at, i.updated_at, i.closed_at, i.due, i.every, i.resolution, \
    i.review_note, i.choices, i.owner_wait, \
    (SELECT group_concat(p.name, ',') FROM \
      (SELECT b.name FROM \
        (SELECT DISTINCT e.branch AS name FROM events e \
          WHERE e.reverted_at IS NULL \
            AND ((e.target_type = 'item' AND e.target_id = CAST(i.id AS TEXT)) \
              OR (e.target_type IN ('tag', 'ref') \
                AND e.target_id > i.id || ':' AND e.target_id < i.id || ';')) \
            AND e.id > coalesce((SELECT max(x.id) FROM events x \
                                  WHERE x.target_type = 'branch' AND x.target_id = e.branch \
                                    AND x.field = 'state' AND x.new_value <> 'active'), 0)) w \
        CROSS JOIN branches b ON b.name = w.name \
        WHERE b.state = 'active' \
          AND b.name = (SELECT nullif(b.name, value) FROM meta WHERE key = 'base_branch') \
        ORDER BY b.name) p), \
    (i.resolution IS NOT NULL AND i.status NOT IN ('done', 'review') \
      AND coalesce((SELECT s.new_value = 'review' \
        FROM (SELECT e.id, e.new_value, e.reverted_at, \
                coalesce((SELECT min(n.id) FROM events n \
                  WHERE n.target_type = 'item' AND n.target_id = e.target_id \
                    AND n.field = 'status' AND n.id > e.id), 9223372036854775807) AS until \
              FROM events e \
              WHERE e.target_type = 'item' AND e.target_id = CAST(i.id AS TEXT) \
                AND e.field = 'status' AND e.new_value IN ('done', 'review') \
                AND coalesce(e.branch, '') NOT GLOB 'discard:*') s \
        LEFT JOIN events r ON r.id = (SELECT max(x.id) FROM events x \
          WHERE x.target_type = 'item' AND x.target_id = CAST(i.id AS TEXT) \
            AND x.field = 'resolution' AND x.id < s.until \
            AND (x.id < s.id OR coalesce(x.branch, '') NOT GLOB 'discard:*')) \
        WHERE CASE WHEN r.id > s.id THEN r.reverted_at ELSE s.reverted_at END IS NULL \
          AND r.new_value IS (SELECT c.new_value FROM events c \
            WHERE c.target_type = 'item' AND c.target_id = CAST(i.id AS TEXT) \
              AND c.field = 'resolution' ORDER BY c.id DESC LIMIT 1) \
        ORDER BY s.id DESC LIMIT 1), 0))";

/// How many columns [`ITEM_COLUMNS`] has: the index of the first one a
/// query adds after them.
pub(crate) const ITEM_COLUMN_COUNT: usize = 24;

/// The version of an item's `title` and `body` (#668), as
/// [`objective_version`](super::project::objective_version) is the objective's: the first 8 hex digits of
/// their SHA-256, each trimmed, with no body and an empty one alike. An
/// agent's own reading of an item an update makes a decision names the
/// version of the text it read, and is refused when another write changed
/// it since (review of abed461: with no judge, the reading of a note
/// rewritten before the update made a decision of a text the agent never
/// read).
pub fn item_version(title: &str, body: Option<&str>) -> String {
    let text = format!("{}\n\n{}", title.trim(), body.unwrap_or("").trim());
    let mut hex = crate::mdarchive::sha256_hex(text.as_bytes());
    hex.truncate(8);
    hex
}

impl Store {
    // ---------------------------------------------------------------- writes

    /// What [`Store::create_item`] refuses, checked without writing: the
    /// title (empty, or with a line break: #363), the priority, a secret in
    /// the title, the body or a reference, the due date and its period, the
    /// parent, the tags and the references. Run it
    /// before the item goes anywhere else (#245): the judge of what is
    /// already recorded sends the title and the body out of the machine,
    /// and a secret has to be refused before that, not after.
    pub fn check_new_item(&self, new: &NewItem) -> Result<()> {
        self.checked_new(new).map(|_| ())
    }

    /// [`Store::check_new_item`], returning the title, the body and the due
    /// date as they are stored.
    fn checked_new<'a>(
        &self,
        new: &'a NewItem,
    ) -> Result<(&'a str, Option<&'a str>, Option<String>)> {
        let title = clean_title(&new.title)?;
        check_priority(new.priority)?;
        let body = clean_opt(new.body.as_deref());
        secrets::refuse("the title", title)?;
        secrets::refuse_opt("the body", body)?;
        let due = new
            .due
            .as_deref()
            .map(|d| check_due(&self.conn, d))
            .transpose()?;
        check_every(due.as_deref(), new.every)?;
        if let Some(p) = new.parent_id {
            check_parent(&self.conn, new.kind, p)?;
        }
        let mut topics = std::collections::BTreeSet::new();
        for tag in &new.tags {
            if tag.trim().is_empty() {
                return Err(Error::invalid("tag is empty"));
            }
            topics.insert(crate::topics::resolve_tag(&self.conn, tag)?);
        }
        if topics.len() > crate::topics::MAX_TAGS_PER_ITEM {
            return Err(Error::invalid(format!(
                "{} topics given: an item is about one to {} subjects",
                topics.len(),
                crate::topics::MAX_TAGS_PER_ITEM
            )));
        }
        for (_, value) in &new.refs {
            checked_reference(value)?;
        }
        Ok((title, body, due))
    }

    pub fn create_item(&mut self, new: NewItem) -> Result<i64> {
        self.create_item_with(new, |_, _| Ok(()))
    }

    /// [`Store::create_item`], with `also` written in the same transaction
    /// once the item exists (its id given): a refusal there creates
    /// nothing. The promotion of a review round's candidate keeps the
    /// item's id on it this way (`rounds`), so a promotion cut midway
    /// never leaves an item its candidate does not know.
    pub(crate) fn create_item_with(
        &mut self,
        new: NewItem,
        also: impl FnOnce(&Writer<'_>, i64) -> Result<()>,
    ) -> Result<i64> {
        let (title, body, due) = self.checked_new(&new)?;
        self.write(|w| {
            // Again under the lock: the parent may have closed since.
            if let Some(p) = new.parent_id {
                check_parent(w.conn, new.kind, p)?;
            }
            let id = w.insert_item(&new, title, body, due.as_deref())?;
            also(w, id)?;
            Ok(id)
        })
    }

    /// Applies the fields set in `patch`, then its references and tags
    /// (removals first), in one transaction: a refusal anywhere leaves the
    /// item as it was (#253). Returns `false` when nothing changed. A field
    /// changed moves `updated_at`; a reference or a tag does not.
    pub fn update_item(&mut self, id: i64, patch: ItemPatch) -> Result<bool> {
        let title = patch.title.as_deref().map(clean_title).transpose()?;
        secrets::refuse_opt("the title", title)?;
        secrets::refuse_opt("the body", patch.body.clone().flatten().as_deref())?;
        if let Some(p) = patch.priority {
            check_priority(p)?;
        }
        if patch.reviewed && (patch.due.is_some() || patch.every.is_some()) {
            return Err(Error::invalid(
                "reviewed moves the due date itself: not with due or every",
            ));
        }
        let new_due = match &patch.due {
            Some(Some(d)) => Some(Some(check_due(&self.conn, d)?)),
            other => other.clone(),
        };
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let mut changed = false;

            // A due date cleared takes its period with it.
            let due = new_due.clone().unwrap_or_else(|| cur.due.clone());
            let every = match patch.every {
                Some(e) => e,
                None if due.is_none() => None,
                None => cur.every,
            };
            // A period stored before the limit (#328) and left as it is does
            // not refuse the change of another field.
            let checked = if every == cur.every {
                every.map(|n| n.min(MAX_EVERY))
            } else {
                every
            };
            check_every(due.as_deref(), checked)?;
            // A period never stands without a date, not even between the
            // two writes (the database checks each): it goes first when the
            // date is cleared and after when the date is set.
            let put_every = |w: &Writer<'_>| -> Result<()> {
                let (old, new) = (
                    cur.every.map(|n| n.to_string()),
                    every.map(|n| n.to_string()),
                );
                w.set_field(id, "every", &every, old.as_deref(), new.as_deref())
            };
            let every_first = due.is_none();
            if every_first && every != cur.every {
                put_every(w)?;
            }
            if due != cur.due {
                w.set_field(id, "due", &due, cur.due.as_deref(), due.as_deref())?;
                changed = true;
            }
            if !every_first && every != cur.every {
                put_every(w)?;
            }
            changed |= every != cur.every;
            // Reviewed with the other fields (#316): the date moves in this
            // write, and a refusal anywhere leaves it where it was.
            if patch.reviewed {
                w.review(id, &cur)?;
                changed = true;
            }

            if let Some(kind) = patch.kind
                && kind != cur.kind
            {
                if !kind.is_work() && !matches!(cur.status, Status::Open | Status::Discarded) {
                    return Err(Error::invalid(format!(
                        "item {id} is {}: a decision or note is open while it holds and \
                         discarded when it no longer does. Close or reopen it first",
                        cur.status
                    )));
                }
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
                        params![search_body(body, cur.resolution.as_deref()), id],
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
                    check_reparent(w.conn, id, p)?;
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
            for (kind, value) in &patch.remove_refs {
                changed |= w.remove_ref(id, *kind, value)?;
            }
            for (kind, value) in &patch.add_refs {
                changed |= w.add_ref(id, *kind, value)?;
            }
            for tag in &patch.remove_tags {
                changed |= w.remove_tag(id, tag)?;
            }
            for tag in &patch.add_tags {
                changed |= w.add_tag(id, tag)?;
            }
            Ok(changed)
        })
    }

    /// What [`Store::update_item`] refuses, with nothing changed: the
    /// patch is applied and undone, so that no refusal of the write is left
    /// out. Run it before the text goes to a judge (#809), as
    /// [`Store::check_new_item`] is for a new item. It takes the write lock
    /// for that long.
    pub fn check_update(&mut self, id: i64, patch: &ItemPatch) -> Result<()> {
        let mut taken = false;
        let undone: Result<()> = self.atomically(|s| {
            s.update_item(id, patch.clone())?;
            taken = true;
            // An error is what undoes it.
            Err(Error::invalid("checked, not written"))
        });
        if taken { Ok(()) } else { undone }
    }

    /// A recurring item was reviewed: its due date moves by its period
    /// until it is after today (local date), so a late review keeps the
    /// schedule (#122). Returns the new due date. With other fields in
    /// the same write: [`ItemPatch::reviewed`].
    pub fn reviewed(&mut self, id: i64) -> Result<String> {
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let next = w.review(id, &cur)?;
            w.touch(id)?;
            Ok(next)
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

    /// Returns whether the reference is new.
    pub fn add_ref(&mut self, id: i64, kind: RefKind, value: &str) -> Result<bool> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.add_ref(id, kind, value)
        })
    }

    /// Moves a file reference to the file's new path (#197, a rename):
    /// the new one added, the old one removed, both in the history.
    pub fn move_file_ref(&mut self, id: i64, from: &str, to: &str) -> Result<()> {
        self.write(|w| {
            w.add_ref(id, RefKind::File, to)?;
            w.remove_ref(id, RefKind::File, from)?;
            Ok(())
        })
    }

    /// Returns whether the item had the reference; the removal goes to the
    /// history like any other change.
    pub fn remove_ref(&mut self, id: i64, kind: RefKind, value: &str) -> Result<bool> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.remove_ref(id, kind, value)
        })
    }

    /// Returns whether the tag is new.
    pub fn add_tag(&mut self, id: i64, tag: &str) -> Result<bool> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.add_tag(id, tag)
        })
    }

    /// Returns whether the item had the tag. Takes the tag as stored (also
    /// one that is not a topic, from before topics) or a topic's alias.
    pub fn remove_tag(&mut self, id: i64, tag: &str) -> Result<bool> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.remove_tag(id, tag)
        })
    }

    // ----------------------------------------------------------------- reads

    pub fn get_item(&self, id: i64) -> Result<Item> {
        get_item(&self.conn, id)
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
                "SELECT l.kind, 1, l.dst_id, i.title, i.status, i.kind
                   FROM links l JOIN items i ON i.id = l.dst_id WHERE l.src_id = ?1
                 UNION ALL
                 SELECT l.kind, 0, l.src_id, i.title, i.status, i.kind
                   FROM links l JOIN items i ON i.id = l.src_id WHERE l.dst_id = ?1
                 ORDER BY 1, 3",
            )?;
            stmt.query_map([id], |r| {
                Ok(LinkInfo {
                    kind: r.get(0)?,
                    outgoing: r.get(1)?,
                    other_id: r.get(2)?,
                    other_kind: r.get(5)?,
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
            returns: self.return_records(id)?,
        })
    }

    /// Events about the item and its links, refs and tags, oldest first.
    pub fn item_events(&self, id: i64) -> Result<Vec<Event>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS}
               FROM events
              WHERE (target_type = 'item' AND target_id = ?1)
                 OR (target_type IN ('ref','tag') AND target_id LIKE ?1 || ':%')
                 OR (target_type = 'link'
                     AND (target_id LIKE ?1 || ':%' OR target_id LIKE '%:' || ?1 || ':%'))
              ORDER BY id"
        ))?;
        let rows = stmt.query_map([id.to_string()], event_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The id of the newest item, 0 when there is none: an item with a
    /// higher one was created since (#617; items are never deleted).
    pub fn last_item(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT coalesce(max(id), 0) FROM items", [], |r| r.get(0))?)
    }
}

impl Writer<'_> {
    /// Inserts item `new` with its creation event, references and tags:
    /// `title`, `body` and `due` as they are stored, already checked
    /// ([`Store::check_new_item`]). Returns its id.
    pub(super) fn insert_item(
        &self,
        new: &NewItem,
        title: &str,
        body: Option<&str>,
        due: Option<&str>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO items(kind, title, body, priority, parent_id, permanent,
                               origin_branch, search_title, search_body, due, every)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                new.kind,
                title,
                body,
                new.priority,
                new.parent_id,
                new.permanent,
                self.actor.branch,
                search_text(title),
                search_body(body, None),
                due,
                new.every,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.event("item", &id.to_string(), "create", None, None, Some(title))?;
        for (kind, value) in &new.refs {
            self.add_ref(id, *kind, value)?;
        }
        for tag in &new.tags {
            self.add_tag(id, tag)?;
        }
        Ok(id)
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

    /// Moves the due date of `cur`, a recurring item just reviewed, by its
    /// period until it is after today (local date): a late review keeps
    /// the schedule (#122). Returns the new date; `updated_at` is the
    /// caller's.
    fn review(&self, id: i64, cur: &Item) -> Result<String> {
        let (Some(due), Some(every)) = (cur.due.as_deref(), cur.every) else {
            return Err(Error::invalid(format!(
                "#{id} is not recurring (no due date with a period): \
                 set it done, or give it a new due date"
            )));
        };
        // NULL past the year 9999, SQLite's last (#328).
        let next: Option<String> = self.conn.query_row(
            "SELECT date(?1, '+' || (?2 * MAX(1, CAST((julianday(date('now', 'localtime'))
                                                      - julianday(?1)) / ?2 AS INTEGER) + 1))
                             || ' days')",
            params![due, every],
            |r| r.get(0),
        )?;
        let Some(next) = next else {
            return Err(Error::invalid(format!(
                "#{id}: due {due}, every {every} days, the next date is past the year 9999: \
                 give it another due date or a shorter period (every, up to {MAX_EVERY})"
            )));
        };
        self.set_field(id, "due", &next, Some(due), Some(&next))?;
        Ok(next)
    }

    fn touch(&self, id: i64) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE items SET updated_at = {NOW} WHERE id = ?1"),
            [id],
        )?;
        Ok(())
    }

    /// Returns whether the reference is new.
    fn add_ref(&self, id: i64, kind: RefKind, value: &str) -> Result<bool> {
        let value = checked_reference(value)?;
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
        Ok(n == 1)
    }

    /// Returns whether the item had the reference. One with a secret, stored
    /// before they were refused (#325), goes to the history masked, in the
    /// event's target too.
    fn remove_ref(&self, id: i64, kind: RefKind, value: &str) -> Result<bool> {
        let value = value.trim();
        let n = self.conn.execute(
            "DELETE FROM refs WHERE item_id = ?1 AND kind = ?2 AND value = ?3",
            params![id, kind, value],
        )?;
        if n == 1 {
            self.event(
                "ref",
                &format!("{id}:{kind}:{}", secrets::mask(value)),
                "delete",
                None,
                Some(value),
                None,
            )?;
        }
        Ok(n == 1)
    }

    /// Returns whether the tag is new. A tag is a topic of the project
    /// (or one of its aliases, stored as the topic): see `topics`.
    fn add_tag(&self, id: i64, tag: &str) -> Result<bool> {
        if tag.trim().is_empty() {
            return Err(Error::invalid("tag is empty"));
        }
        let tag = crate::topics::resolve_tag(self.conn, tag)?;
        let tag = tag.as_str();
        let (has, count): (bool, i64) = self.conn.query_row(
            "SELECT coalesce(max(name = ?2), 0), count(*) FROM tags WHERE item_id = ?1",
            params![id, tag],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if !has && count as usize >= crate::topics::MAX_TAGS_PER_ITEM {
            return Err(Error::invalid(format!(
                "#{id} already has {} topics: an item is about one to {} subjects",
                count,
                crate::topics::MAX_TAGS_PER_ITEM
            )));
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
        Ok(n == 1)
    }

    fn remove_tag(&self, id: i64, tag: &str) -> Result<bool> {
        let raw = tag.trim();
        let stored: Vec<String> = self
            .conn
            .prepare("SELECT name FROM tags WHERE item_id = ?1")?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let slug = crate::topics::slug(raw);
        let name = match stored.iter().find(|s| *s == raw || **s == slug) {
            Some(s) => s.clone(),
            // An alias or another spelling of a topic the item has.
            None => match crate::topics::resolve_tag(self.conn, raw) {
                Ok(t) if stored.contains(&t) => t,
                _ => return Ok(false),
            },
        };
        self.conn.execute(
            "DELETE FROM tags WHERE item_id = ?1 AND name = ?2",
            params![id, name],
        )?;
        self.event(
            "tag",
            &format!("{id}:{name}"),
            "delete",
            None,
            Some(&name),
            None,
        )?;
        Ok(true)
    }
}

/// The parent of a new item of `kind`: it exists, and new work does not go
/// under closed work. A note or decision on closed work is fine (#230): it
/// holds, it does not reopen anything.
fn check_parent(conn: &Connection, kind: Kind, parent: i64) -> Result<()> {
    let p = get_item(conn, parent)?;
    if p.status.is_closed() && kind.is_work() {
        return Err(Error::invalid(format!(
            "parent item {parent} is {}",
            p.status
        )));
    }
    Ok(())
}

/// A due date as stored: a real calendar day written `YYYY-MM-DD`.
fn check_due(conn: &Connection, due: &str) -> Result<String> {
    let due = due.trim();
    let ok: bool = conn.query_row("SELECT date(?1) IS ?1", [due], |r| r.get(0))?;
    if ok {
        Ok(due.to_owned())
    } else {
        Err(Error::invalid(format!(
            "due date {due:?}: write a calendar day as YYYY-MM-DD"
        )))
    }
}

/// The longest period of a recurring item, in days (ten years): more is a
/// typing mistake, such as a date in the period's place (#328).
const MAX_EVERY: i64 = 3650;

/// A period needs a due date to move, and is a number of days from 1 to
/// [`MAX_EVERY`].
fn check_every(due: Option<&str>, every: Option<i64>) -> Result<()> {
    match every {
        Some(n) if n <= 0 => Err(Error::invalid(format!(
            "every {n}: the period is a number of days, 1 or more"
        ))),
        Some(n) if n > MAX_EVERY => Err(Error::invalid(format!(
            "every {n}: the period is a number of days, up to {MAX_EVERY}"
        ))),
        Some(_) if due.is_none() => Err(Error::invalid(
            "every needs a due date: the first day it is due",
        )),
        _ => Ok(()),
    }
}

pub(crate) fn get_item(conn: &Connection, id: i64) -> Result<Item> {
    conn.query_row(
        &format!("SELECT {ITEM_COLUMNS} FROM items i WHERE i.id = ?1"),
        [id],
        item_from_row,
    )
    .optional()?
    .ok_or(Error::NotFound(id))
}

/// The columns [`event_from_row`] reads.
pub(crate) const EVENT_COLUMNS: &str = "id, target_type, target_id, action, field, old_value, \
     new_value, session_id, branch, at, reverted_at";
/// The number of columns in [`EVENT_COLUMNS`]: the index of a column added
/// after them.
pub(crate) const EVENT_COLUMN_COUNT: usize = 11;

pub(crate) fn event_from_row(r: &Row<'_>) -> rusqlite::Result<Event> {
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
}

pub(crate) fn item_from_row(r: &Row<'_>) -> rusqlite::Result<Item> {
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
        due: r.get(16)?,
        every: r.get(17)?,
        resolution: r.get(18)?,
        review_note: r.get(19)?,
        choices: Choice::parse(r.get::<_, Option<String>>(20)?.as_deref()),
        owner_wait: r.get(21)?,
        pending_on: r
            .get::<_, Option<String>>(22)?
            .map(|s| s.split(',').map(str::to_owned).collect())
            .unwrap_or_default(),
        unapproved: r.get(23)?,
    })
}

/// The title, without the spaces around it: refused empty or with a line
/// break inside (#363). It is shown on its item's line in every list of
/// one line per item (`ls`, `todo`, the children in `show`, the start's
/// lists and index), where what follows a break would read as another
/// entry or a section of nomd's own.
pub(crate) fn clean_title(title: &str) -> Result<&str> {
    let t = title.trim();
    if t.is_empty() {
        Err(Error::invalid("title is empty"))
    } else if t.contains(crate::render::is_line_break) {
        Err(Error::invalid(
            "the title has a line break: a title is one line, shown on its item's line in \
             the lists. Put the rest in the body",
        ))
    } else {
        Ok(t)
    }
}

pub(crate) fn clean_opt(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

/// A reference's value as it is stored: never empty, nor with a secret
/// (#325), which would go into the history too, in the event's target.
fn checked_reference(value: &str) -> Result<&str> {
    let value = value.trim();
    if value.is_empty() {
        return Err(Error::invalid("reference value is empty"));
    }
    secrets::refuse("the reference", value)?;
    Ok(value)
}

pub(super) fn check_priority(p: u8) -> Result<()> {
    if p > 4 {
        Err(Error::invalid(format!(
            "priority {p} is out of range 0..=4"
        )))
    } else {
        Ok(())
    }
}

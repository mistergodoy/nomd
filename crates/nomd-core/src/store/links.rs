//! Links between items, the parent of an item, and the items a text cites as
//! `#N` with no link.

use rusqlite::{Connection, OptionalExtension, params};

use super::items::{ITEM_COLUMNS, get_item, item_from_row};
use super::{Store, Writer};
use crate::model::{Item, LinkKind, Status};
use crate::{Error, Result};

impl Store {
    /// `src <kind> dst`. Refuses a `blocks` link that would close a cycle,
    /// or one from a decision or note (#323), and a link of another kind
    /// that is already there the other way round (#331).
    pub fn link(&mut self, src: i64, kind: LinkKind, dst: i64) -> Result<()> {
        self.write(|w| w.link(src, kind, dst))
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

    /// Items `text` cites as `#N` and `before` did not, that item `id` has
    /// no link with (#239): the links an agent means and leaves out. A
    /// citation names what the text is about, so a link is likely; the
    /// agent decides. Left out: `id` itself, ids that are no item,
    /// discarded items, `id`'s parent and children (already tied), items
    /// linked to it in either direction.
    pub fn unlinked_citations(&self, id: i64, text: &str, before: &str) -> Result<Vec<Item>> {
        let old = crate::context::cited_ids(before);
        let me = self.get_item(id)?;
        let mut out = Vec::new();
        for n in crate::context::cited_ids(text) {
            if n == id || old.contains(&n) || me.parent_id == Some(n) {
                continue;
            }
            let found: Option<Item> = self
                .conn
                .query_row(
                    &format!("SELECT {ITEM_COLUMNS} FROM items i WHERE i.id = ?1"),
                    [n],
                    item_from_row,
                )
                .optional()?;
            let Some(item) = found else { continue };
            if item.status == Status::Discarded || item.parent_id == Some(id) {
                continue;
            }
            let linked: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM links WHERE (src_id = ?1 AND dst_id = ?2) \
                 OR (src_id = ?2 AND dst_id = ?1))",
                params![id, n],
                |r| r.get(0),
            )?;
            if !linked {
                out.push(item);
            }
        }
        Ok(out)
    }

    /// Every live item whose title, body or resolution cites `#N` with no
    /// link, with the items it cites ([`Store::unlinked_citations`]), in id
    /// order: the review of what was written before the creation pointed
    /// it out (#240). `only`: just that item. Live: not archived, not
    /// discarded. A pair that cites itself both ways comes once, under the
    /// first item: one link settles it.
    pub fn citations_without_links(&self, only: Option<i64>) -> Result<Vec<(Item, Vec<Item>)>> {
        let ids: Vec<i64> = match only {
            Some(id) => vec![self.get_item(id)?.id],
            None => {
                let mut stmt = self.conn.prepare(
                    "SELECT id FROM items WHERE NOT archived AND status <> 'discarded' ORDER BY id",
                )?;
                stmt.query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            }
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            let item = self.get_item(id)?;
            let text = format!(
                "{}\n{}\n{}",
                item.title,
                item.body.as_deref().unwrap_or(""),
                item.resolution.as_deref().unwrap_or("")
            );
            let cited: Vec<Item> = self
                .unlinked_citations(id, &text, "")?
                .into_iter()
                .filter(|c| seen.insert((id.min(c.id), id.max(c.id))))
                .collect();
            if !cited.is_empty() {
                out.push((item, cited));
            }
        }
        Ok(out)
    }
}

/// Would `src blocks dst` close a cycle? True when `src` is reachable from
/// `dst` through existing `blocks` links. (SQLite does not allow `WITH`
/// inside triggers, so this check lives here.)
pub(crate) fn blocks_cycle(conn: &Connection, src: i64, dst: i64) -> Result<bool> {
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

/// Can the existing item `id` move under `parent`? The parent must exist
/// and must not close a cycle: `id` is neither `parent` nor one of its
/// ancestors. (SQLite does not allow `WITH` inside triggers, so this check
/// lives here.) Shared by `update_item` and the restore of a discard
/// (#268), which puts back an earlier parent that a change elsewhere may
/// have turned into a cycle. A new item's parent is `check_parent`.
pub(crate) fn check_reparent(conn: &Connection, id: i64, parent: i64) -> Result<()> {
    get_item(conn, parent)?;
    let cycle: bool = conn.query_row(
        "WITH RECURSIVE up(id) AS (
             SELECT ?1
             UNION
             SELECT i.parent_id FROM items i JOIN up ON i.id = up.id
              WHERE i.parent_id IS NOT NULL)
         SELECT EXISTS (SELECT 1 FROM up WHERE id = ?2)",
        params![parent, id],
        |r| r.get(0),
    )?;
    if cycle {
        return Err(Error::invalid(format!(
            "item {parent} is {id} or a descendant of it: parent cycle"
        )));
    }
    Ok(())
}

pub(crate) fn link_id(src: i64, kind: LinkKind, dst: i64) -> String {
    format!("{src}:{dst}:{kind}")
}

/// The item a link says is replaced: the superseded one, or the duplicate.
pub(crate) fn replaced_by_link(src: i64, kind: LinkKind, dst: i64) -> Option<i64> {
    match kind {
        LinkKind::Supersedes => Some(dst),
        LinkKind::Duplicates => Some(src),
        LinkKind::Blocks | LinkKind::Related => None,
    }
}

/// Refuses a link whose replaced item is still open (rule 5 of #228).
pub(crate) fn replaced_is_closed(
    conn: &Connection,
    src: i64,
    kind: LinkKind,
    dst: i64,
) -> Result<()> {
    if let Some(r) = replaced_by_link(src, kind, dst)
        && !get_item(conn, r)?.status.is_closed()
    {
        return Err(Error::invalid(format!(
            "#{r} is still open: what is {} is closed first (discard it, or \
             close it as done), then linked",
            if kind == LinkKind::Supersedes {
                "superseded"
            } else {
                "a duplicate"
            }
        )));
    }
    Ok(())
}

/// Whether the link is there the other way round: `dst <kind> src`.
pub(crate) fn mirrored(conn: &Connection, src: i64, kind: LinkKind, dst: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = ?3)",
        params![dst, src, kind],
        |r| r.get(0),
    )?)
}

/// Refuses a link already there the other way round (#331): `related` has no
/// direction, so it would be the same link twice, and two items cannot each
/// replace the other. For `blocks` it is a cycle, which [`blocks_cycle`] finds.
pub(crate) fn not_mirrored(conn: &Connection, src: i64, kind: LinkKind, dst: i64) -> Result<()> {
    if kind == LinkKind::Blocks || !mirrored(conn, src, kind, dst)? {
        return Ok(());
    }
    Err(Error::invalid(if kind == LinkKind::Related {
        format!(
            "#{src} and #{dst} are already linked (#{dst} related #{src}): related has no \
             direction, one link is enough"
        )
    } else {
        format!(
            "#{dst} {kind} #{src} already, and the two cannot hold both ways: if that one is \
             wrong, remove it first (link with remove; nomd unlink)"
        )
    }))
}

/// The links that say item `id` is replaced by another, as (src, kind, dst).
pub(crate) fn replacing_links(conn: &Connection, id: i64) -> Result<Vec<(i64, LinkKind, i64)>> {
    Ok(conn
        .prepare(
            "SELECT src_id, kind, dst_id FROM links
              WHERE (kind = 'supersedes' AND dst_id = ?1)
                 OR (kind = 'duplicates' AND src_id = ?1)
              ORDER BY src_id, dst_id",
        )?
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// The refusal to reopen item `id` while `links` say it is replaced (#322).
/// The trigger `items_replaced_stays_closed` holds it in the database.
pub(crate) fn stays_replaced(id: i64, links: &[(i64, LinkKind, i64)]) -> Result<()> {
    if links.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = links
        .iter()
        .map(|(src, kind, dst)| format!("#{src} {kind} #{dst}"))
        .collect();
    Err(Error::invalid(format!(
        "#{id} is replaced by another item ({}), and what is replaced stays closed: to reopen \
         it, remove the link first (link with remove; nomd unlink)",
        list.join(", ")
    )))
}

impl Writer<'_> {
    /// [`Store::link`] in the write's transaction.
    pub(crate) fn link(&self, src: i64, kind: LinkKind, dst: i64) -> Result<()> {
        if src == dst {
            return Err(Error::invalid("an item cannot be linked to itself"));
        }
        let w = self;
        let from = get_item(w.conn, src)?;
        get_item(w.conn, dst)?;
        // Only work blocks work (#323): a decision or note holds while
        // it is open and never finishes, so the work after it would
        // never start. The to-do list does not count one either.
        if kind == LinkKind::Blocks && !from.kind.is_work() {
            return Err(Error::invalid(format!(
                "#{src} is a {}: it holds while open and never finishes, so it blocks \
                 nothing. Link it as related; work that waits on a choice is blocked by \
                 the task that makes it",
                from.kind
            )));
        }
        not_mirrored(w.conn, src, kind, dst)?;
        // What is replaced is closed first (audit of 10/12/2026).
        replaced_is_closed(w.conn, src, kind, dst)?;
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
    }
}

/// Whether items `a` and `b` are linked, either way, by any link.
pub(super) fn links_between(conn: &Connection, a: i64, b: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM links WHERE (src_id = ?1 AND dst_id = ?2) \
         OR (src_id = ?2 AND dst_id = ?1))",
        params![a, b],
        |r| r.get(0),
    )?)
}

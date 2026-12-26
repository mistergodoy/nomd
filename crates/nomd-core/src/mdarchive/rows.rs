//! The rows of `md_files`: how one is read, the lock under which an archive
//! and a put back change them, and which row stands for a content or for a
//! path.

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use super::MdFile;
use crate::Result;

/// The columns of a [`MdFile`], as [`md_from_row`] reads them.
pub(super) const MD_COLUMNS: &str = "id, path, sha256, lines, parts, archive_path, status, \
    parts_read, duplicate_of, done_at, note, category, summary, worktree, \
    (SELECT s.id FROM sessions s WHERE s.id = md_files.reader_session AND s.ended_at IS NULL
        AND md_files.status = 'pending')";

pub(super) fn md_from_row(r: &Row<'_>) -> rusqlite::Result<MdFile> {
    let read: String = r.get(7)?;
    Ok(MdFile {
        id: r.get(0)?,
        path: r.get(1)?,
        sha256: r.get(2)?,
        lines: r.get(3)?,
        parts: r.get(4)?,
        archive_path: r.get(5)?,
        status: r.get(6)?,
        parts_read: read.split(',').filter_map(|p| p.parse().ok()).collect(),
        duplicate_of: r.get(8)?,
        done_at: r.get(9)?,
        note: r.get(10)?,
        category: r.get(11)?,
        summary: r.get(12)?,
        worktree: r.get(13)?,
        held_by: r.get(14)?,
    })
}

/// The row of archived file `id`, if there is one.
pub(super) fn md_row(conn: &Connection, id: i64) -> Result<Option<MdFile>> {
    let sql = format!("SELECT {MD_COLUMNS} FROM md_files WHERE id = ?1");
    Ok(conn.query_row(&sql, [id], md_from_row).optional()?)
}

/// A transaction that takes the database first: an archive and a put back, of
/// this process or another, take turns by it, and neither sees the other
/// halfway (#474).
pub(super) fn md_lock(conn: &Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
}

/// The row a new copy of the content `sha256` is a duplicate of: the first
/// still archived on its own, pending or converted, whose conversion stands
/// for the copy's. That may be a duplicate its first copy, put back unread,
/// handed the conversion to (`hand_over`, #474). Never a row put back, nor
/// a duplicate: whether a row put back was converted before it went back
/// is not recorded, and a duplicate is converted only as a copy of another
/// (#639). With none, the copy is archived to convert: a content read
/// before and put back is read again, which costs a reading and duplicates
/// nothing, as the agent searches before it records.
pub(super) fn first_copy(conn: &Connection, sha256: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM md_files
              WHERE sha256 = ?1
                AND (status = 'pending' OR status = 'converted' AND duplicate_of IS NULL)
              ORDER BY id LIMIT 1",
            [sha256],
            |r| r.get(0),
        )
        .optional()?)
}

/// The note of a duplicate of row `of`, archived as converted.
pub(super) fn duplicate_note(of: i64) -> String {
    format!("same content as md #{of}")
}

/// Hands the conversion of row `first`, a first copy put back before it
/// was converted, to its duplicates (#474). A duplicate is archived as
/// converted only because its first copy is read: with that one put back
/// unread, the content would never reach the database, and the duplicate,
/// out of the worktree, would no longer be loaded either. The first of them
/// still archived (the lowest id) becomes pending, the first copy of the
/// content, with the classification of the one put back when it has none
/// (it is the same text); the others still archived point at it. One put
/// back before stays as it is. Run in the transaction of the put back, so
/// the rows change together. Returns the new first copy, id and path.
pub(super) fn hand_over(conn: &Connection, first: i64) -> Result<Option<(i64, String)>> {
    let heir: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, path FROM md_files
              WHERE duplicate_of = ?1 AND status = 'converted'
              ORDER BY id LIMIT 1",
            [first],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((id, _)) = &heir else {
        return Ok(None);
    };
    conn.execute(
        "UPDATE md_files
            SET status = 'pending', duplicate_of = NULL, note = NULL, done_at = NULL,
                category = COALESCE(category, (SELECT category FROM md_files WHERE id = ?2)),
                summary = COALESCE(summary, (SELECT summary FROM md_files WHERE id = ?2))
          WHERE id = ?1",
        params![id, first],
    )?;
    conn.execute(
        "UPDATE md_files
            SET duplicate_of = ?1, note = CASE WHEN note = ?3 THEN ?4 ELSE note END
          WHERE duplicate_of = ?2 AND status = 'converted'",
        params![id, first, duplicate_note(first), duplicate_note(*id)],
    )?;
    Ok(heir)
}

/// The row that put a file of the content `sha256` back at `path`, if any:
/// a file there with that content is the user's again, and the scan leaves
/// it where it is. Decided by the rows of that path, not by the first row
/// with the content, which may be another copy's, the one it was a
/// duplicate of (#274). Whichever worktree the row was archived from: one
/// gone went back into the one asking (#421), and the row does not say
/// which that was.
pub(super) fn put_back_row(conn: &Connection, sha256: &str, path: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM md_files
              WHERE sha256 = ?1 AND path = ?2 AND status = 'restored'
              ORDER BY id LIMIT 1",
            params![sha256, path],
            |r| r.get(0),
        )
        .optional()?)
}

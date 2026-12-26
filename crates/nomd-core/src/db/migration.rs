//! Bringing the schema up to date: one transaction per migration, the copy
//! before the first one of a database with something to keep, and the mark that
//! tells a migration stopped or under way from the start of one.

use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::copies::{PRE_MIGRATION_KEEP, backup};
use super::wait::{Patience, busy, each_statement_waits, wait_until};
use super::{
    MIGRATIONS, file, has_table, meanwhile, meta, not_newer, reader, rows, schema_version,
    set_meta, user_version,
};
use crate::{Error, Result};

/// The versions whose migration rebuilds a table other tables refer to by
/// foreign key (#555): 26, whose step rebuilds items to put two statuses in
/// its CHECK (#591). SQLite drops such a table only with foreign keys off
/// (the drop deletes its rows first, and every row that refers to one
/// breaks), and the pragma does nothing inside a transaction: the step
/// runs with them off and checks them before its commit, as SQLite's
/// procedure for changing a table asks.
const REBUILDS: &[i64] = &[26];

/// Applies the pending migrations alone (`migrate_with`), with the waits of an
/// [`open`](super::open): for a test of what they do.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let out = migrate_with(conn, Patience::until(None));
    // Its waits were the migration's: from here on each statement waits up
    // to the full timeout.
    out.and(each_statement_waits(conn))
}

/// Applies pending migrations, each in its own transaction.
/// Refuses a database written by a newer binary.
///
/// Each step takes the write lock (`BEGIN IMMEDIATE`), reads the version
/// again under it and applies only the migration of that version (#243).
/// It asks for the lock before reading anything: a read that becomes a
/// write may get `SQLITE_BUSY` at once, without the busy handler (see
/// `wal`), and no step, nor the reindex after them, starts as one (#476).
/// Another process may be migrating the same database: the MCP server and
/// the SessionStart hook open it together at the start of a session. With
/// the version read once, before the steps, both applied every migration:
/// the second failed on one that does not run twice (`duplicate column
/// name`), or wrote an older version over the newer schema, and no nomd
/// opened the database again. The first read takes no lock: an
/// up-to-date database, the common case, opens without the write lock.
///
/// Waiting for the lock while another connection migrates lasts as long
/// as the version moves (#476). SQLite's busy handler polls, it does not
/// queue: the other connection takes the lock again right after each of
/// its steps, before the waiting one wakes up to try, so the busy timeout
/// (`BUSY_TIMEOUT`) ran over its whole migration, and a slow one (a
/// debug build on a loaded machine) failed the wait with "database is
/// locked". It gives up after a timeout in which the version did not go
/// up: it stood still, or went back, which is no migration getting on.
/// Opened with a deadline ([`open_until`](super::open_until)), it gives up at the deadline
/// too, however the version moves: each wait is cut there.
///
/// Before the first step it applies to a database with something to keep,
/// a connection backs it up (`pre_migration_backup`), under the same lock.
/// A new one (version 0) has nothing to keep, nor one that holds only what
/// the migrations put in a new database (`nothing_to_keep`): a creation
/// under way, or stopped. Each step on a database with something to keep
/// leaves a mark of the version it reached and of what the database holds
/// then (`MIGRATING`). A connection that finds the database as a step of
/// this binary left it (another connection's, or an open's that stopped)
/// takes no copy: the one from where that migration started holds all
/// there is. One an older binary moved on or wrote to in between is copied
/// as it is then, whatever copy came before (#476). The connection that
/// took the last step itself, with no commit of another one since
/// (`PRAGMA data_version`), goes on without looking. The mark of a
/// creation that builds of before `MIGRATING` left (`CREATING`) is
/// nothing to keep, and goes with the first step. In each step, what
/// the released SQL of that migration does not handle comes before it, in
/// the same transaction (`before_migration`).
///
/// A step that rebuilds a table (`REBUILDS`) runs with foreign keys off,
/// set before its transaction, and `foreign_key_check` must find nothing
/// before it commits. The version read before the lock decides it; if the
/// one under the lock needs the other setting (another process migrated
/// meanwhile), the step lets go of the lock and starts over. Foreign keys
/// are on again when this returns, whatever happened.
pub(super) fn migrate_with(conn: &mut Connection, patience: Patience) -> Result<()> {
    let out = migrate_steps(conn, patience);
    let on = conn.pragma_update(None, "foreign_keys", true);
    out.and(on.map_err(Error::from))
}

fn migrate_steps(conn: &mut Connection, patience: Patience) -> Result<()> {
    let supported = schema_version();
    wait_until(conn, patience.deadline())?;
    let mut found = user_version(conn)?;
    // What this connection's last step left (#476).
    struct Left {
        /// The version it reached.
        version: i64,
        /// `PRAGMA data_version` under its lock: another connection's
        /// commit since changes it, this one's does not.
        seen: i64,
        /// Whether the database had something to keep.
        keep: bool,
    }
    let mut left: Option<Left> = None;
    while found < supported {
        let rebuild = REBUILDS.contains(&found);
        conn.pragma_update(None, "foreign_keys", !rebuild)?;
        wait_until(conn, patience.deadline())?;
        // By a shared reference, so that the wait below can read the
        // version on this connection: the `&mut` one of
        // `transaction_with_behavior` would stay borrowed by the attempt.
        // Nothing is open on it, held here by `&mut`.
        let tx = match Transaction::new_unchecked(conn, TransactionBehavior::Immediate) {
            Ok(tx) => tx,
            Err(e) if busy(&e) => {
                meanwhile("migrate busy");
                // The wait for the lock ran out (a window, or the
                // deadline). Another connection migrating takes it again
                // right after each of its steps, before this one wakes up
                // to try: a window runs over its whole migration, not one
                // step (#476).
                // While the version goes up it is getting on: wait again,
                // unless the deadline came.
                if patience.over() {
                    return Err(e.into());
                }
                let now = user_version(conn)?;
                if now <= found {
                    return Err(e.into());
                }
                found = now;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        found = user_version(&tx)?;
        if found >= supported {
            // Another connection finished it meanwhile.
            break;
        }
        if REBUILDS.contains(&found) != rebuild {
            // Another connection moved it to a step that needs the other
            // setting of the foreign keys: start the step over.
            drop(tx);
            continue;
        }
        let Some(sql) = usize::try_from(found).ok().map(|i| MIGRATIONS[i]) else {
            return Err(Error::invalid(format!(
                "database schema version {found} is not one nomd writes"
            )));
        };
        // Found as this connection's last step left it, nothing to look
        // at; otherwise a copy when the database may hold what no copy
        // does (#476, [`MIGRATING`]).
        let seen = data_version(&tx)?;
        let keep = match &left {
            Some(left) if left.version == found && left.seen == seen => left.keep,
            _ => back_up_if_needed(&tx, found, patience)?,
        };
        let broken = if rebuild {
            broken_foreign_keys(&tx)?
        } else {
            Vec::new()
        };
        // The message says it is the migration, and which one: a failure
        // here leaves the database at `found`, and every open repeats it.
        before_migration(&tx, found)
            .and_then(|()| Ok(tx.execute_batch(sql)?))
            .and_then(|()| {
                if rebuild {
                    foreign_keys_hold(&tx, &broken)
                } else {
                    Ok(())
                }
            })
            .map_err(|e| {
                Error::invalid(format!(
                    "migrating the database from schema version {found} to {}: {e}",
                    found + 1
                ))
            })?;
        found += 1;
        migration_reached(&tx, found, keep)?;
        tx.pragma_update(None, "user_version", found)?;
        tx.commit()?;
        left = Some(Left {
            version: found,
            seen,
            keep,
        });
        meanwhile("migrated");
    }
    not_newer(found)
}

/// The key of `meta` that marks a migration by this binary of a database
/// with something to keep, under way or stopped (#476): `<N> <version>
/// <fingerprint>`, `N` the binary's schema version, `version` the one its
/// last step reached and the fingerprint of what that step left
/// (`fingerprint`). Written in the transaction of each step; the last one
/// takes it away. A creation leaves none: what the database holds says it
/// is one (`nothing_to_keep`).
///
/// A connection that first reads the database midway through another
/// connection's migration, or where an open left one that stopped, cannot
/// tell by the version alone whether it is as that migration left it:
/// copies by connections taking turns at the database, or by opens trying
/// again a migration that fails midway, would push the one from where it
/// started out of the rotation. The mark at the version, with the
/// fingerprint of what the database holds now, tells it: the copy from
/// where the migration started holds all there is, and it takes no other.
///
/// Older binaries do not write it. One that moved the database on leaves
/// the mark behind the version, or none in what was a creation; one that
/// wrote to it where it stood, at its own version (between two steps, or
/// after a migration stopped), leaves a fingerprint that no longer
/// matches, or no mark in what was a creation. Either way the database is
/// copied as it is then, whatever copy the migration took before. Without
/// the mark, a database with something to keep is at the start of a
/// migration, and copied.
const MIGRATING: &str = "migrating";

/// The key of `meta` that builds of this code before [`MIGRATING`], never
/// released, wrote in each step of a creation (#476): the version it
/// reached, taken away when it was done. One stopped midway left it, in a
/// database with nothing else but what the migrations put in. It is
/// nothing to keep (`nothing_to_keep`): taken for data, it got that
/// database a copy it did not need. Each step of this binary takes it away
/// (`migration_reached`): the version it gives is behind from then on, and
/// left at the end it would stay in the database for good.
pub(super) const CREATING: &str = "creating";

/// Whether the database at `found` has something to keep, read under a
/// step's lock by a connection that did not leave it so itself (#476,
/// [`MIGRATING`]). Backed up first when the copy from where the migration
/// started may not hold it all: always, but when it has nothing to keep or
/// is as a step of this binary left it (the mark at `found`, with the
/// fingerprint of what it holds now).
fn back_up_if_needed(conn: &Connection, found: i64, patience: Patience) -> Result<bool> {
    if found == 0 || nothing_to_keep(conn)? {
        return Ok(false);
    }
    let ours = format!("{} {found} ", schema_version());
    let mark = migration_mark(conn)?;
    let left_so = match mark.as_deref().and_then(|m| m.strip_prefix(&ours)) {
        Some(print) => print == fingerprint(conn)?,
        None => false,
    };
    if !left_so {
        pre_migration_backup(conn, patience)?;
    }
    Ok(true)
}

/// The mark of a migration under way or stopped ([`MIGRATING`]): `None`
/// when there is none, or no `meta`.
pub(super) fn migration_mark(conn: &Connection) -> Result<Option<String>> {
    if !has_table(conn, "meta")? {
        return Ok(None);
    }
    meta(conn, MIGRATING)
}

/// Marks that this binary's migration reached `version` ([`MIGRATING`]), with
/// the fingerprint of what the database holds, in the transaction of the step;
/// only in a database with something to keep (`keep`). At this binary's
/// version the migration is done, and the mark goes. The mark of a creation by
/// an earlier build ([`CREATING`]) goes in any step (`meta` comes with the
/// first one).
pub(super) fn migration_reached(conn: &Connection, version: i64, keep: bool) -> Result<()> {
    let supported = schema_version();
    set_meta(conn, CREATING, None)?;
    if version >= supported {
        return set_meta(conn, MIGRATING, None);
    }
    if !keep {
        return Ok(());
    }
    let mark = format!("{supported} {version} {}", fingerprint(conn)?);
    set_meta(conn, MIGRATING, Some(&mark))
}

/// `PRAGMA data_version` of `conn`: another connection's commit changes
/// it, one of `conn`'s does not.
fn data_version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "data_version", |r| r.get(0))?)
}

/// Whether the database of `conn` holds only what the migrations put in a
/// new one (#476): no row in its tables but the topic they create, which
/// any change to the topics moves on from (`topics_version` past 1, and an
/// event), and in `meta` that version at 1, the search index's
/// (`search_version`), the mark of a migration ([`MIGRATING`]) and that of
/// a creation by an earlier build ([`CREATING`]). The search index is
/// built from the rest (`data_tables`).
///
/// A creation under way, another connection's, or stopped: the version
/// alone does not tell it from an old database at that version, and under
/// load a connection that first read it then copied it, 2 times in 1569
/// runs of `two_connections_creating_a_database_migrate_it_once`.
pub(super) fn nothing_to_keep(conn: &Connection) -> Result<bool> {
    for table in data_tables(conn)? {
        let any: bool = match table.as_str() {
            "topics" => continue,
            "meta" => conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM meta
                  WHERE key NOT IN ('search_version', ?1, ?2)
                    AND NOT (key = 'topics_version' AND value = '1'))",
                [MIGRATING, CREATING],
                |r| r.get(0),
            )?,
            _ => conn.query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM {})", quoted(&table)),
                [],
                |r| r.get(0),
            )?,
        };
        if any {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The tables of the database of `conn` that hold rows of their own, by
/// name: not SQLite's (`sqlite_*`), nor the search index, virtual tables
/// that keep theirs in tables of their own (`shadow`).
fn data_tables(conn: &Connection) -> Result<Vec<String>> {
    rows(
        conn,
        r"SELECT name FROM pragma_table_list
           WHERE schema = 'main' AND type = 'table' AND name NOT LIKE 'sqlite\_%' ESCAPE '\'
           ORDER BY name",
        [],
        |r| r.get(0),
    )
}

/// `name` as an SQL identifier.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// What the database of `conn` holds, in 32 hex digits (#476,
/// [`MIGRATING`]): every row of its tables (`data_tables`), in whatever
/// order they come, but the mark of a migration; not the schema. Two reads
/// give the same one unless a row was written, added or taken away in
/// between.
pub(super) fn fingerprint(conn: &Connection) -> Result<String> {
    use rusqlite::types::ValueRef;
    use sha2::{Digest, Sha256};
    let mut all = Sha256::new();
    for table in data_tables(conn)? {
        let meta = table == "meta";
        let mut stmt = conn.prepare(&if meta {
            "SELECT * FROM meta WHERE key IS NOT ?1".to_owned()
        } else {
            format!("SELECT * FROM {}", quoted(&table))
        })?;
        let columns = stmt.column_count();
        let mut rows = if meta {
            stmt.query([MIGRATING])?
        } else {
            stmt.query([])?
        };
        // Each row's digest added up: the same rows give the same sum in
        // any order.
        let (mut count, mut sum) = (0u64, 0u128);
        while let Some(row) = rows.next()? {
            let mut one = Sha256::new();
            for i in 0..columns {
                match row.get_ref(i)? {
                    ValueRef::Null => one.update([0u8]),
                    ValueRef::Integer(n) => {
                        one.update([1u8]);
                        one.update(n.to_le_bytes());
                    }
                    ValueRef::Real(x) => {
                        one.update([2u8]);
                        one.update(x.to_bits().to_le_bytes());
                    }
                    ValueRef::Text(t) => {
                        one.update([3u8]);
                        one.update((t.len() as u64).to_le_bytes());
                        one.update(t);
                    }
                    ValueRef::Blob(b) => {
                        one.update([4u8]);
                        one.update((b.len() as u64).to_le_bytes());
                        one.update(b);
                    }
                }
            }
            let mut head = [0u8; 16];
            head.copy_from_slice(&one.finalize()[..16]);
            sum = sum.wrapping_add(u128::from_le_bytes(head));
            count += 1;
        }
        all.update((table.len() as u64).to_le_bytes());
        all.update(table.as_bytes());
        all.update(count.to_le_bytes());
        all.update(sum.to_le_bytes());
    }
    Ok(all.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The rows that break a foreign key: `table row N -> parent`.
fn broken_foreign_keys(conn: &Connection) -> Result<Vec<String>> {
    rows(conn, "PRAGMA foreign_key_check", [], |r| {
        Ok(format!(
            "{} row {} -> {}",
            r.get::<_, String>(0)?,
            r.get::<_, Option<i64>>(1)?
                .map_or_else(|| "?".to_owned(), |n| n.to_string()),
            r.get::<_, String>(2)?
        ))
    })
}

/// Refuses a rebuild that left rows breaking a foreign key (the first
/// few, by table and row). What broke one before it (`before`) is not its
/// doing, and not a reason to stop every open: verify names it.
fn foreign_keys_hold(conn: &Connection, before: &[String]) -> Result<()> {
    let new: Vec<String> = broken_foreign_keys(conn)?
        .into_iter()
        .filter(|b| !before.contains(b))
        .take(5)
        .collect();
    if new.is_empty() {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "foreign keys broken after rebuilding a table: {}",
            new.join(", ")
        )))
    }
}

/// What the SQL of the migration from version `found` does not handle,
/// done before it in its transaction (#246). A released migration is never
/// edited: a database that already ran it would never run the edit, and its
/// schema would drift from the one the code expects. What it misses is
/// handled here, for the databases that have not run it yet.
fn before_migration(conn: &Connection, found: i64) -> Result<()> {
    if found == 17 {
        conn.execute_batch(BEFORE_0018)?;
    }
    Ok(())
}

/// Before 0018 (#246). 0018 recreates the trigger that refuses to close an
/// item with a task, bug or debt open under it, then discards the decisions
/// and notes outside open and discarded that another item supersedes. Until
/// v17 one could be in progress or blocked, with work open under it, and
/// superseded: discarding it aborted the migration, and every open by a
/// binary with 0018 failed. It cannot close while that work is open, so it
/// still holds: back to open, in the history, as 0018 does with the ones no
/// item supersedes. 0018 then leaves it alone, and the work under it is left
/// as it was.
const BEFORE_0018: &str = "
CREATE TEMP TABLE knowledge_held AS
SELECT i.id, i.status, i.archived
  FROM items i
 WHERE i.kind IN ('decision','note') AND i.status NOT IN ('open','discarded')
   AND EXISTS (SELECT 1 FROM links l WHERE l.dst_id = i.id AND l.kind = 'supersedes')
   AND EXISTS (SELECT 1 FROM items c
                WHERE c.parent_id = i.id AND c.kind IN ('task','bug','debt')
                  AND c.status NOT IN ('done','discarded'));
INSERT INTO events(target_type, target_id, action, field, old_value, new_value)
SELECT 'item', CAST(id AS TEXT), 'update', 'status', status, 'open' FROM knowledge_held;
INSERT INTO events(target_type, target_id, action, field, old_value, new_value)
SELECT 'item', CAST(id AS TEXT), 'update', 'archived', '1', '0'
  FROM knowledge_held WHERE archived = 1;
UPDATE items SET status = 'open', blocked_reason = NULL, closed_at = NULL, archived = 0,
                 claimed_by = NULL, claimed_at = NULL,
                 updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
 WHERE id IN (SELECT id FROM knowledge_held);
DROP TABLE knowledge_held;
";

/// Backs the database up before `conn` migrates it
/// (`backups/pre-v<N>-<time>.db`, `N` this binary's version). Runs under
/// the migration's write lock, from a second connection: `VACUUM INTO`
/// does not run inside a transaction, and the lock lets readers through,
/// so the copy is the state the migration starts from, taken once even
/// when two processes migrate together.
///
/// Nothing to copy in memory. Nor is it called for a new database, one with
/// nothing to keep, or one as a step of this binary left it
/// (`back_up_if_needed`, [`MIGRATING`]). So a migration that fails midway,
/// tried again by every open, takes no copy at each try: the one from where
/// it started is the one the older binary opens, and the rotation would push
/// it out.
///
/// The wait for another connection's lock ends by the open's deadline
/// (#476): the write lock of the database is held all the while.
fn pre_migration_backup(conn: &Connection, patience: Patience) -> Result<()> {
    if let Some(path) = file(conn) {
        backup(
            &reader(path, patience)?,
            &format!("pre-v{}", schema_version()),
            PRE_MIGRATION_KEEP,
        )?;
    }
    Ok(())
}

//! The way of a file out of the worktree: copied into the archive, checked
//! there and recorded before it leaves.
//!
//! **Archive** ([`archive`]): each file to convert is copied to
//! `<database dir>/archive/<first 12 of its SHA-256>/<16 hex>/<its
//! path>` (inside `.git`, so out of the worktree and of what Claude Code
//! loads), in a folder made new for it, never shared with another row
//! (#474: two worktrees may archive the same path with the same content
//! at once, and one taking its copy back would take the other's), the
//! copy checked against its checksum there, and it gets a row in
//! `md_files`; only then it leaves the worktree (#415). Whatever fails,
//! or stops the process, a file is in the worktree or recorded with its
//! copy, never in the archive alone, where nothing would find it; `nomd
//! verify` compares the rows with the archive. It leaves under the
//! database's lock, the rows read again: a put back, which looks at the
//! worktree with that lock held, may have come between the row and that,
//! found the file still there and taken it as put back; then it stays,
//! as a file put back at its path with its content stays at the next
//! scan, whichever row was put back (#474: two scans of the worktree may
//! record it twice before either takes it out, and one row be put back
//! while the other, still archived, keeps its copy, to convert as it
//! says). It leaves by the folders of its path held open, checked and
//! removed by one handle (#643). A duplicate is archived
//! as converted, pointing at the first copy, and an empty file as
//! converted too, with the note [`EMPTY_NOTE`]: a session is never told
//! to read a file with no part. A first copy put back before it is
//! converted hands the conversion to its first duplicate still archived,
//! which becomes pending, the others and a later copy of the content
//! pointing at it (#474): otherwise the content would reach neither the
//! database nor, out of the worktree, the agent. So the first copy is
//! read again as each row is written, in the transaction of the INSERT,
//! which takes the database first as a put back does: a put back between
//! the scan and the archive may have moved it, or left none.
//!
//! A **symbolic link** (`AGENTS.md -> CLAUDE.md`) is what Claude Code
//! reads through it: the scan inventories the content it points to, and
//! the archive keeps a copy of that content as a file of its own, never the
//! link, which in the archive would point somewhere else or to a live file
//! (#273). The content is read before anything moves (what it points to
//! may be archived first), and the link leaves the worktree, like any
//! file, only once the copy is checked and recorded; what it points to
//! stays where it is, unless the scan archives it on its own row. Put
//! back, it comes back as a file. Outside git, a link to a folder is not
//! followed, as git does not follow one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::inventory::{Action, Found, is_symlink, put_back};
use super::origin::canonical;
use super::text::{EMPTY_NOTE, sha256_hex};
use super::{MD_COLUMNS, MdFile, md_from_row, meanwhile};
use crate::folder::{self, Folder, Removed, Sub};
use crate::{Error, Result, Store};

/// Where the archive lives, next to the database file.
pub fn archive_dir(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .map_or_else(|| PathBuf::from("archive"), |d| d.join("archive"))
}

/// A file the archive recorded ([`archive_files`]): its row, as it stood
/// under the database's lock when the file left the worktree, or was left
/// there (#474).
#[derive(Debug, Clone)]
pub struct Archived {
    pub row: MdFile,
    /// The file was left in the worktree, put back meanwhile: the row put
    /// back, this one (then `restored`) or another of its path and content
    /// (then this one stays archived with its copy, to convert as it says).
    pub left: Option<i64>,
}

/// [`archive_files`], the rows alone.
pub fn archive(
    store: &mut Store,
    root: &Path,
    archive_root: &Path,
    found: &[Found],
) -> Result<Vec<MdFile>> {
    Ok(archive_files(store, root, archive_root, found)?
        .into_iter()
        .map(|a| a.row)
        .collect())
}

/// Archives the files `found` marks to archive into `archive_root` and
/// records them (see the module docs), each with `root`, the worktree it
/// leaves, where it goes back (#421). Returns what became of each, in
/// order, its row as it stood under the database's lock once its file was
/// out, or left in the worktree: what the scan said of a file may have
/// changed since (#474). Whether it is a duplicate, and of which row, is
/// decided again as its row is written ([`Action::Duplicate`]); and a file
/// put back meanwhile, by another process, while it was still in the
/// worktree, is left where the put back found it ([`Archived::left`],
/// `take_out`), its row `restored` if that was the one put back.
///
/// A file leaves the worktree only once its copy is checked and recorded
/// (#415): whatever fails, or stops the process, it is in the worktree or
/// recorded with its copy, never in the archive alone. Each copy goes into
/// a folder of its own (`Copied`), never shared with another row, so
/// taking one back never takes another's. The first failure stops the
/// archive with an error that names the file, left in place with nothing
/// recorded; the files archived before it stay archived. A symbolic link is
/// archived by the content it points to, read before anything moves
/// (#273).
pub fn archive_files(
    store: &mut Store,
    root: &Path,
    archive_root: &Path,
    found: &[Found],
) -> Result<Vec<Archived>> {
    // Read now: a link may point to a file archived before its turn, and
    // from the archive its relative target would point elsewhere (#273).
    let mut linked: HashMap<&str, std::io::Result<Vec<u8>>> = found
        .iter()
        .filter(|f| !matches!(f.action, Action::Keep(_)) && is_symlink(&f.at(root)))
        .map(|f| (f.path.as_str(), std::fs::read(f.at(root))))
        .collect();
    let mut written = Vec::new();
    for f in found {
        if matches!(f.action, Action::Keep(_)) {
            continue;
        }
        let link = linked.remove(f.path.as_str());
        let done = archive_one(store, f, root, archive_root, link).map_err(|why| {
            let before = match written.len() {
                0 => String::new(),
                n => format!(" ({n} file(s) archived before it: `nomd md ls`)"),
            };
            Error::invalid(format!("{}: {why}; left in place{before}", f.path))
        })?;
        written.push(done);
    }
    Ok(written)
}

/// The copy of a file in the archive (#415), in a folder of its own:
/// `<first 12 of its SHA-256>/<16 hex digits>/<its path>`. The folder is
/// made new, by a call that refuses one already there (another name tried
/// if it was), so no other row, from this process or another, a scan of
/// another worktree with the same path and content included, ever has its
/// copy there: taking this one back ([`Copied::undo`]) never takes a copy
/// another row points to (#474). The same content archived again gets a
/// copy of its own too.
struct Copied {
    /// Relative to the archive, with forward slashes: the row's
    /// `archive_path`.
    rel: String,
    /// The folder of its own.
    own: PathBuf,
    /// The copy.
    file: PathBuf,
}

impl Copied {
    /// Writes `content`, of `f`, into a folder of its own made in the
    /// archive at `archive_root`, as a file made new, and checks it there
    /// against `f`'s checksum. On failure what was made is taken back, and
    /// `Err` says why.
    fn write(
        archive_root: &Path,
        f: &Found,
        content: &[u8],
    ) -> std::result::Result<Copied, String> {
        let cannot = |why: String| format!("cannot write its copy in the archive ({why})");
        let top = archive_root.join(&f.sha256[..12]);
        std::fs::create_dir_all(&top).map_err(|e| cannot(e.to_string()))?;
        let mut tries = 0;
        let (name, own) = loop {
            let name = folder::random_hex();
            let own = top.join(&name);
            match std::fs::create_dir(&own) {
                Ok(()) => break (name, own),
                Err(e)
                    if e.kind() == std::io::ErrorKind::AlreadyExists && tries < folder::TRIES =>
                {
                    tries += 1;
                }
                Err(e) => return Err(cannot(e.to_string())),
            }
        };
        let copied = Copied {
            rel: format!("{}/{name}/{}", &f.sha256[..12], f.path),
            file: own.join(&f.path),
            own,
        };
        let checked = copied
            .file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                let mut out = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&copied.file)?;
                std::io::Write::write_all(&mut out, content)?;
                drop(out);
                std::fs::read(&copied.file)
            })
            .map(|b| sha256_hex(&b) == f.sha256);
        match checked {
            Ok(true) => Ok(copied),
            Ok(false) => {
                copied.undo();
                Err(cannot("it does not match its checksum".into()))
            }
            Err(e) => {
                copied.undo();
                Err(cannot(e.to_string()))
            }
        }
    }

    /// Takes the copy back, and the folders made for it, from the deepest
    /// up to its own, each only while empty. Nobody else writes in them:
    /// the folder of its own was made new by this archive.
    fn undo(&self) {
        let _ = std::fs::remove_file(&self.file);
        let mut dir = self.file.parent();
        while let Some(d) = dir.filter(|d| d.starts_with(&self.own)) {
            if std::fs::remove_dir(d).is_err() || d == self.own {
                break;
            }
            dir = d.parent();
        }
    }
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
pub(super) fn first_copy(conn: &rusqlite::Connection, sha256: &str) -> Result<Option<i64>> {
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
fn duplicate_note(of: i64) -> String {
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
pub(super) fn hand_over(conn: &rusqlite::Connection, first: i64) -> Result<Option<(i64, String)>> {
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

/// The row of `f`, archived at `rel` from the worktree at `root`. Returns
/// its id.
///
/// Whether it is a duplicate, and of which row ([`first_copy`]), is read
/// here, in the transaction of the INSERT, which takes the database first,
/// as a put back does (#474): not what the scan said, which another
/// process may have changed since. A put back of the row the scan named,
/// before its conversion, may have handed the conversion to a duplicate,
/// or left no row still archived; pointing at it, the copy would be
/// converted only by a row that never will be. And another scan may have
/// archived the content in between: the copy is its duplicate.
fn insert_md(store: &Store, f: &Found, rel: &str, root: &Path) -> Result<i64> {
    let tx = rusqlite::Transaction::new_unchecked(
        store.connection(),
        rusqlite::TransactionBehavior::Immediate,
    )?;
    let duplicate_of = match f.action {
        Action::Empty => None,
        _ => first_copy(&tx, &f.sha256)?,
    };
    // Converted as it is archived: a duplicate, read in its first copy, and
    // an empty file, with nothing to read (#354).
    let converted: Option<String> = match duplicate_of {
        Some(of) => Some(duplicate_note(of)),
        None => (f.action == Action::Empty).then(|| EMPTY_NOTE.to_owned()),
    };
    tx.execute(
        "INSERT INTO md_files(path, sha256, bytes, lines, parts, archive_path, status,
                              duplicate_of, done_at, session_id, note, worktree)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6,
                 CASE WHEN ?9 IS NULL THEN 'pending' ELSE 'converted' END, ?7,
                 CASE WHEN ?9 IS NULL THEN NULL
                      ELSE strftime('%Y-%m-%dT%H:%M:%SZ','now') END,
                 ?8, ?9, ?10)",
        params![
            f.path,
            f.sha256,
            f.bytes as i64,
            f.lines as i64,
            f.parts as i64,
            rel,
            duplicate_of,
            store.actor().session_id,
            converted,
            // The memory is of no worktree (#702).
            f.memory.is_none().then(|| root.to_string_lossy())
        ],
    )?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(id)
}

/// Archives `f`, in the worktree at `root`, into the archive at
/// `archive_root`: its content (for a symbolic link, `link`, what it
/// pointed to when the archive began) checked against the scan, written as
/// a file of its own in a folder of its own and checked there ([`Copied`]),
/// recorded with `root`, and only then it leaves the worktree (#415), under
/// the database's lock ([`take_out`]), or is left there, put back
/// meanwhile. On any failure, `Err` says why and what was done is undone:
/// it stays, with no row and nothing new in the archive.
fn archive_one(
    store: &Store,
    f: &Found,
    root: &Path,
    archive_root: &Path,
    link: Option<std::io::Result<Vec<u8>>>,
) -> std::result::Result<Archived, String> {
    let from = &f.at(root);
    let is_link = link.is_some();
    let what = if is_link {
        "what the symbolic link points to"
    } else {
        "it"
    };
    let content = link
        .unwrap_or_else(|| std::fs::read(from))
        .map_err(|e| format!("cannot read {what} ({e})"))?;
    if sha256_hex(&content) != f.sha256 {
        return Err(format!("{what} changed since the scan"));
    }
    let copied = Copied::write(archive_root, f, &content)?;
    meanwhile("copied");
    let id = insert_md(store, f, &copied.rel, root).map_err(|e| {
        copied.undo();
        format!("cannot record it ({e})")
    })?;
    meanwhile("recorded");
    // The auto memory is only copied (#702).
    if f.memory.is_some() {
        let row = store
            .md_file(id)
            .map_err(|e| format!("cannot read its row again ({e}); md #{id} stays recorded"))?;
        return Ok(Archived { row, left: None });
    }
    take_out(store, id, f, root, is_link, &copied)
}

/// Takes `f`, recorded as row `id` with its copy `copied`, out of the
/// worktree at `root` ([`remove`], #415). In a transaction that takes the database
/// first, as a put back does ([`Store::md_restore`]), which looks at the
/// worktree and writes in it with that lock held: the two take turns, and
/// neither sees the other halfway (#474). The rows are read again under
/// the lock, and the file stays where it is when the scan, run now, would
/// leave it there: put back at its path with its content ([`put_back`]),
/// by its own row or by another. A put back meanwhile found the file still
/// there, as archived, and took it as put back, the user's again; the row
/// put back may be another than this one, which read alone would still say
/// archived: two scans of the worktree record the file twice before either
/// takes it out, the second row a duplicate of the first, and either one is
/// put back. The row put back comes back `restored`; another stays archived
/// with its copy, to convert as it says (the first copy put back unread
/// has handed it the conversion, `hand_over`), its file the one put back.
/// Otherwise it leaves, if it is still what was archived (a link is only a
/// name: what it points to stays), and a put back after that writes it
/// again. Either way, what is returned is the row as it stood under the
/// lock, and which row put the file back.
///
/// When it cannot leave (it changed, or cannot be removed), the row is
/// deleted in the same transaction and the copy taken back, and `Err` says
/// why. A row that cannot be deleted (a duplicate recorded since points at
/// it), or a database that cannot be taken, leaves the row recorded with
/// its copy, and `Err` says that too: the next scan archives the file as
/// its duplicate.
fn take_out(
    store: &Store,
    id: i64,
    f: &Found,
    root: &Path,
    is_link: bool,
    copied: &Copied,
) -> std::result::Result<Archived, String> {
    let kept = |why: String| format!("{why}; md #{id} stays recorded with its copy");
    let tx = rusqlite::Transaction::new_unchecked(
        store.connection(),
        rusqlite::TransactionBehavior::Immediate,
    )
    .map_err(|e| kept(format!("cannot take the database to remove it ({e})")))?;
    let again = |e: Error| kept(format!("cannot read its row again ({e})"));
    let row = tx
        .query_row(
            &format!("SELECT {MD_COLUMNS} FROM md_files WHERE id = ?1"),
            [id],
            md_from_row,
        )
        .optional()
        .map_err(|e| again(e.into()))?;
    let Some(row) = row else {
        copied.undo();
        return Err(format!("its row, md #{id}, went while it was archived"));
    };
    let left = if row.status == "restored" {
        Some(id)
    } else {
        put_back(&tx, &f.sha256, &f.path).map_err(again)?
    };
    if left.is_some() {
        return Ok(Archived { row, left });
    }
    meanwhile("taking");
    let removed = remove(root, f, is_link);
    // Out of the worktree, nothing to write: the lock goes with `tx`.
    let Err(why) = removed else {
        return Ok(Archived { row, left: None });
    };
    let forgot = tx
        .execute("DELETE FROM md_files WHERE id = ?1", [id])
        .and_then(|_| tx.commit());
    if forgot.is_err() {
        return Err(kept(why));
    }
    copied.undo();
    Err(why)
}

/// Takes the file `f` of the worktree at `root` away, if it is still what
/// was archived, or the link it is (#643). By the worktree's folders held
/// open one by one, none followed if it is a link (symbolic, or a
/// junction), as a put back goes in: by its path, a folder made a link
/// since the scan would take away a file somewhere else with that content.
/// The file is read and checked by the handle it is taken away by: on
/// Windows nobody writes in it, moves it or puts another in its place from
/// one to the other; on Unix what is at its name then must be the file
/// read, and a file saved over it by a rename stays (what is left is the
/// instant between that check and `unlinkat`, and one written in place
/// after it is read, which no Unix call closes). `Err` says why it stays.
fn remove(root: &Path, f: &Found, is_link: bool) -> std::result::Result<(), String> {
    let cannot = |e: std::io::Error| {
        let what = if is_link {
            "the symbolic link"
        } else {
            "it from the worktree"
        };
        format!("cannot remove {what} ({e})")
    };
    let changed = || "it changed while it was archived".to_owned();
    let mut names: Vec<&std::ffi::OsStr> = Vec::new();
    for c in Path::new(&f.path).components() {
        match c {
            std::path::Component::Normal(n) => names.push(n),
            _ => return Err("not a path inside the worktree".to_owned()),
        }
    }
    let Some((name, folders)) = names.split_last() else {
        return Err("no path".to_owned());
    };
    // The root may be a link itself, given so by who runs the scan: the
    // folder it leads to. All are held to the end, so that on Windows none
    // moves.
    let mut held = vec![Folder::open(&canonical(root)).map_err(cannot)?];
    for n in folders {
        let up = held.last().expect("the worktree's folder");
        held.push(match up.sub(n).map_err(cannot)? {
            Sub::Folder(dir) => dir,
            Sub::Link => {
                return Err(format!(
                    "{} in its path is now a link (symbolic link or junction)",
                    n.to_string_lossy()
                ));
            }
            Sub::Missing | Sub::NotFolder => return Err(changed()),
        });
    }
    let dir = held.last().expect("the worktree's folder");
    meanwhile("reached");
    if is_link {
        return match dir.unlink(name).map_err(cannot)? {
            true => Ok(()),
            false => Err(changed()),
        };
    }
    let Some(mut file) = dir.take(name).map_err(cannot)? else {
        return Err(changed());
    };
    let mut content = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut content)
        .map_err(|e| format!("cannot read it again before removing it ({e})"))?;
    if sha256_hex(&content) != f.sha256 {
        return Err(changed());
    }
    meanwhile("checked");
    match dir.remove(name, &file).map_err(cannot)? {
        Removed::Done => Ok(()),
        Removed::Moved | Removed::Replaced => Err(changed()),
    }
}

/// What `nomd verify` finds between `md_files` and the archive (#415).
#[derive(Debug, Default)]
pub(crate) struct ArchiveCheck {
    /// Rows whose copy is not in the archive: `md #3 notes.md`.
    pub missing: Vec<String>,
    /// Rows whose copy cannot be read or no longer matches its checksum.
    pub changed: Vec<String>,
    /// Files of the archive no row points to, relative to it.
    pub unrecorded: Vec<String>,
}

impl Store {
    /// Compares the rows of `md_files` with the archive at `archive_root`
    /// (#415): a row whose copy is gone or changed, and a file no row
    /// points to, which nothing else would find. Only the folders of the
    /// archive's layout are looked into (`<first 12 of a SHA-256>/`).
    pub(crate) fn md_archive_check(&self, archive_root: &Path) -> Result<ArchiveCheck> {
        let mut out = ArchiveCheck::default();
        let rows = self.md_files(None)?;
        for f in &rows {
            match std::fs::read(archive_root.join(&f.archive_path)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    out.missing.push(format!("md #{} {}", f.id, f.path));
                }
                Err(e) => out
                    .changed
                    .push(format!("md #{} {} (cannot read it: {e})", f.id, f.path)),
                Ok(b) if sha256_hex(&b) != f.sha256 => {
                    out.changed.push(format!("md #{} {}", f.id, f.path));
                }
                Ok(_) => {}
            }
        }
        let recorded: std::collections::HashSet<&str> =
            rows.iter().map(|f| f.archive_path.as_str()).collect();
        let Ok(top) = std::fs::read_dir(archive_root) else {
            return Ok(out);
        };
        let mut dirs: Vec<PathBuf> = top
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.len() == 12
                    && name.bytes().all(|c| c.is_ascii_hexdigit())
                    && e.file_type().is_ok_and(|t| t.is_dir())
            })
            .map(|e| e.path())
            .collect();
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                // Not followed: a link here is an entry of its own.
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    dirs.push(path);
                } else if let Ok(rel) = path.strip_prefix(archive_root) {
                    let rel = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/");
                    if !recorded.contains(rel.as_str()) {
                        out.unrecorded.push(rel);
                    }
                }
            }
        }
        out.unrecorded.sort();
        Ok(out)
    }
}

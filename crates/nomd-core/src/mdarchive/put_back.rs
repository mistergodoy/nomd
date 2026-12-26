//! A file put back into its worktree, by the folders of its path held open.
//!
//! **Putting a file back** (#421): the worktree's own folder is held open
//! from the moment it is taken for the one the file goes into: the one it
//! was archived from is opened (a link there not followed) before git's
//! record of it is read, and what is checked of it, its `.git` leading to
//! that record and back, is read by the folder held, which the record's
//! path must lead to, and which must still be at its path once all is
//! read. That folder, never its path opened again, is what the file goes
//! into. It goes in by the worktree's folders held open one by one (module
//! `folder`: `openat` on Unix, handles on Windows), each opened by its
//! name in the one above and never followed if it is a link (symbolic, or
//! a junction); a missing one is made, and opened as it is made. The file
//! is made under a fresh name in the last one, written, and given its own
//! by a rename that replaces nothing: never over a file or a link, so two
//! put backs that reach one path, from two worktrees or two processes, do
//! not write over each other, and the file is there whole or not at all.
//! Before a byte goes in, after the last, and once it has its name, it is
//! checked to be where it was made: the worktree's path still leading to
//! the folder held (a file at its root too), every folder below at its
//! name in the one above, the same one (by identity), and no other name (a
//! hard link) given to the file. Otherwise it is emptied and taken back,
//! by what it is (Windows: its handle; Unix: its name in the folder held,
//! once checked to be it), and the put back is refused; a folder made goes
//! the same way, only while empty. A worktree whose own folder is a link
//! (its path as git or the caller gives it, which git gives resolved) is
//! refused, as a link where a folder of the path is.
//!
//! What that guards against is another process of the same user (an
//! agent, an editor, a script) changing the worktree while a file goes
//! back: nomd never writes through a link, into a file it did not make or
//! out of the worktree's folders, and never takes away what it did not
//! make. What stays out: the archive is that user's to read, so the copy
//! is no secret from such a process, which can read it while it is
//! written (on Unix; Windows shares the file with nobody) or keep it by a
//! hard link made once the last check passed, when the file is in its
//! place like any other of the worktree. On Windows a folder held, the
//! worktree's own included, is not shared for deleting, and neither it nor
//! a folder above it can be renamed or moved while it is held. On Unix
//! nothing stops a folder held from moving, the worktree's own or one
//! above it: one moved out of the worktree while the copy is written
//! carries it there until the next check takes it back (emptied, by the
//! folder held, wherever it went), and a move between the checks of two
//! folders of the way, or a swap between the check of what is at a name
//! and its `unlinkat`, is a window no Unix call closes. Where the
//! system has no rename that replaces nothing (a Unix other than Linux
//! and macOS, or a file system without one), a folder is made under its
//! own name and opened by it, and one put there in between would be taken
//! for it. A worktree whose root is not UTF-8 (Unix) is kept in the row as
//! text, as every worktree path in the database: no record of git matches
//! it, and a file archived from it goes into the one asking, as from one
//! gone.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};

use super::origin::{Root, home};
use super::rows::{hand_over, md_lock};
use super::{MdFile, MdStatus, meanwhile};
use crate::folder::{self, Folder, Id, Kind, Meta, Removed, Sub};
use crate::text::sha256_hex;
use crate::{Error, Result, Store};

/// Why a file was not put back ([`write_back`]).
pub(super) enum NotBack {
    /// A file or a link other than its archived copy is at its path now:
    /// not overwritten.
    There,
    /// Anything else, in a few words.
    Cannot(String),
}

/// What [`write_back`] did.
pub(super) enum Back {
    /// The copy was written, to take back if the row cannot change.
    Written(Written),
    /// Its archived copy was at its path already, a file of its own with
    /// that content ([`found_there`]): left by a put back that could not
    /// record it, or put there by hand. Nothing written.
    Found,
}

/// The way from a worktree's folder to where a file goes back, held open
/// folder by folder ([`folder`]): what [`write_back`] makes goes in by
/// it, and is taken back by it.
pub(super) struct Way {
    /// The worktree's folder.
    root: Root,
    /// The folders of the path, outermost first.
    pub(super) folders: Vec<WayFolder>,
}

/// A folder on a [`Way`].
pub(super) struct WayFolder {
    name: OsString,
    dir: Folder,
    /// Which one it is: [`Way::in_place`] checks it by name.
    id: Id,
    /// Made by this put back: taken back with it.
    pub(super) made: bool,
    /// Where it is, for what is said.
    at: PathBuf,
}

impl Way {
    /// The way from `into`, the worktree's folder, down `folders`, each
    /// entered in turn ([`Way::enter`]); when one cannot be, those made are
    /// taken back.
    fn down(into: Root, folders: &[&OsStr]) -> std::result::Result<Way, NotBack> {
        let mut way = Way {
            root: into,
            folders: Vec::new(),
        };
        for (i, n) in folders.iter().enumerate() {
            if let Err(why) = way.enter(n) {
                let shown: Vec<_> = folders[..=i].iter().map(|n| n.to_string_lossy()).collect();
                return Err(back_out(way, format!("{} {why}", shown.join("/"))));
            }
        }
        Ok(way)
    }

    /// The folder the file goes in.
    fn last(&self) -> &Folder {
        self.folders.last().map_or(&self.root.dir, |f| &f.dir)
    }

    /// Where that folder is, for what is said.
    fn at(&self) -> &Path {
        self.folders.last().map_or(&self.root.at, |f| &f.at)
    }

    /// One folder further: `name`, the folder there, or one made where
    /// nothing is. `Err` says what is there instead, to follow its name: a
    /// link (symbolic, or a junction), which would take the copy where it
    /// points, out of the worktree or into another one, or no folder.
    fn enter(&mut self, name: &OsStr) -> std::result::Result<(), String> {
        let up = self.last();
        let mut tried = false;
        let (dir, made) = loop {
            match up.sub(name) {
                Ok(Sub::Folder(dir)) => break (dir, false),
                Ok(Sub::Link) => {
                    return Err(
                        "is a link (symbolic link or junction): the copy would go where it points"
                            .into(),
                    );
                }
                Ok(Sub::NotFolder) => return Err("is not a folder".into()),
                Ok(Sub::Missing) if !tried => {
                    tried = true;
                    match up.make(name) {
                        Ok(dir) => break (dir, true),
                        // Made meanwhile, by someone else: as it is now.
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(format!("cannot be made ({e})")),
                    }
                }
                Ok(Sub::Missing) => return Err("went as soon as it was made".into()),
                Err(e) => return Err(format!("cannot be read ({e})")),
            }
        };
        let id = match dir.meta() {
            Ok(m) => m.id,
            Err(e) => {
                if made {
                    let _ = up.unmake(name, dir);
                }
                return Err(format!("cannot be read ({e})"));
            }
        };
        let at = self.at().join(name);
        self.folders.push(WayFolder {
            name: name.to_os_string(),
            dir,
            id,
            made,
            at,
        });
        Ok(())
    }

    /// Whether every folder on the way is still in its place: the
    /// worktree's folder at its path ([`Root::in_place`]), then each at its
    /// name in the one above, the same one ([`Id`]), a folder and not a
    /// link, checked name by name from the worktree's folder down. On
    /// Windows none of them can have moved, held as they are ([`folder`]);
    /// on Unix one can, the worktree's folder or one above it too, and a
    /// file made in it would be where it went.
    fn in_place(&self) -> bool {
        if !self.root.in_place() {
            return false;
        }
        let mut up = &self.root.dir;
        for f in &self.folders {
            match up.look(&f.name) {
                Ok(Some(m)) if m.kind == Kind::Folder && m.id == f.id => {}
                _ => return false,
            }
            up = &f.dir;
        }
        true
    }

    /// Takes away the folders made, deepest first, each only while it is
    /// the one made and empty: one someone put something in stays, and
    /// says nothing. Says, to follow an error, each that stays for another
    /// reason.
    fn unmake(self) -> Vec<String> {
        let Way { root, mut folders } = self;
        let mut left = Vec::new();
        while let Some(f) = folders.pop() {
            if !f.made {
                continue;
            }
            let up = folders.last().map_or(&root.dir, |u| &u.dir);
            // Deleted by someone else (no name left): nothing to say.
            let deleted = f.dir.meta().is_ok_and(|m| m.links == 0);
            match up.unmake(&f.name, f.dir) {
                Ok(Removed::Done) => {}
                Ok(Removed::Moved | Removed::Replaced) if deleted => {}
                Ok(Removed::Moved) => left.push(format!(
                    "the folder made at {} was moved away meanwhile, and is left where it went",
                    f.at.display()
                )),
                Ok(Removed::Replaced) => left.push(format!(
                    "the folder made at {} was moved away meanwhile, and is left where it \
                     went; the one there now is left as it is",
                    f.at.display()
                )),
                Err(e) if folder::not_empty(&e) => {}
                Err(e) => left.push(format!("the folder made at {} stays ({e})", f.at.display())),
            }
        }
        left
    }
}

/// What of a put back taken back stays, each after `; `, to follow an
/// error; empty when nothing.
fn what_stays(left: Vec<String>) -> String {
    left.iter().map(|l| format!("; {l}")).collect()
}

/// What [`write_back`] made: the file, open from its making on, at `name`
/// in the last folder of `way`, to take back if the row cannot change.
pub(super) struct Written {
    pub(super) way: Way,
    file: std::fs::File,
    /// Its name there: a fresh one ([`Folder::create`]) until it gets its
    /// own.
    name: OsString,
    /// Where it is, for what is said.
    at: PathBuf,
}

impl Written {
    /// Whether it is still where it was made, as it was made: every folder
    /// on its way in place ([`Way::in_place`]), the entry at its name the
    /// file itself, and no other name (a hard link) given to it. `Err`
    /// says what changed.
    fn alone(&self) -> std::result::Result<(), String> {
        if !self.way.root.in_place() {
            return Err(format!(
                "the worktree's folder at {} was moved, or something else put at its path, \
                 while it was put back",
                self.way.root.at.display()
            ));
        }
        if !self.way.in_place() {
            return Err("a folder on its way changed while it was put back".into());
        }
        let mine = Meta::of(&self.file)
            .map_err(|e| format!("the file made for it cannot be read ({e})"))?;
        if !matches!(self.way.last().look(&self.name), Ok(Some(m)) if m.id == mine.id) {
            return Err("the file made for it was moved or replaced while it was put back".into());
        }
        if mine.links != 1 {
            return Err(
                "another name (a hard link) was given to the file made for it while it was put back"
                    .into(),
            );
        }
        Ok(())
    }

    /// The file with `content` written in it, checked before the first byte
    /// and after the last ([`Written::alone`]), or taken back.
    fn filled(mut self, content: &[u8]) -> std::result::Result<Written, NotBack> {
        if let Err(why) = self.alone() {
            return Err(taken(self, &why, false));
        }
        let copied =
            std::io::Write::write_all(&mut self.file, content).and_then(|()| self.file.sync_all());
        if let Err(e) = copied {
            return Err(taken(self, &e.to_string(), true));
        }
        meanwhile("written");
        if let Err(why) = self.alone() {
            return Err(taken(self, &why, true));
        }
        Ok(self)
    }

    /// Takes the file back, emptied first: whatever has it meanwhile (a
    /// name given to it, a folder that took it elsewhere), the copy is not
    /// left in it. Its name goes by what the file is ([`Folder::remove`]).
    /// Returns the way, and what of it stays.
    fn unwrite(self) -> (Way, Vec<String>) {
        let Written {
            way,
            file,
            name,
            at,
        } = self;
        let mut left = Vec::new();
        let emptied = match file.set_len(0) {
            Ok(()) => ", emptied",
            Err(e) => {
                left.push(format!(
                    "the file made at {} cannot be emptied ({e})",
                    at.display()
                ));
                ""
            }
        };
        // Its names before its own goes: another one someone gave it (a
        // hard link), or on Unix the place it was moved to; none, and it
        // was deleted.
        let names = Meta::of(&file).map_or(1, |m| m.links);
        let removed = way.last().remove(&name, &file);
        let named = names > 0;
        match removed {
            Ok(Removed::Done) if names > 1 => left.push(format!(
                "another name (a hard link) given to the file made at {} meanwhile is \
                 left{emptied}",
                at.display()
            )),
            Ok(Removed::Done) => {}
            Ok(Removed::Moved) if named => left.push(format!(
                "the file made at {} was moved away meanwhile, and is left where it \
                 went{emptied}",
                at.display()
            )),
            Ok(Removed::Moved) => {}
            Ok(Removed::Replaced) if named => left.push(format!(
                "the file made at {} was moved away meanwhile, and is left where it \
                 went{emptied}; the one there now is left as it is",
                at.display()
            )),
            Ok(Removed::Replaced) => left.push(format!(
                "another file is at {} now, left as it is",
                at.display()
            )),
            Err(e) => left.push(format!(
                "the file made at {} stays{emptied} ({e})",
                at.display()
            )),
        }
        (way, left)
    }

    /// Takes back the file and the folders made for it, each only while
    /// it is the one made ([`Written::unwrite`], [`Way::unmake`]): what
    /// someone put in their place, or in them, meanwhile stays. What of
    /// it stays, and why, is said ([`what_stays`]).
    pub(super) fn undo(self) -> String {
        let (way, mut left) = self.unwrite();
        left.extend(way.unmake());
        what_stays(left)
    }
}

/// Writes the archived copy at `copy`, of SHA-256 `sha256`, back as `rel`
/// in the worktree whose folder is `into`, held since it was taken for
/// that one ([`home`]) (#421, #415), by the way to it held open folder by
/// folder ([`Way`], [`folder`]): each folder is opened by its name in the
/// one above, never followed if it is a link (symbolic, or a junction),
/// which would take the copy where it points, out of the worktree or into
/// another one; one missing is made, and opened as it is made. The file is
/// made under a fresh name in the last folder, and gets
/// its own by a rename that replaces nothing: so two put backs going to
/// one path, from two worktrees or two processes, never write over each
/// other, nor over what someone put there meanwhile, and the file is
/// there whole or not at all.
///
/// Before a byte goes in, after the last one, and once the file has its
/// name, it is checked to be where it was made and as it was made
/// ([`Written::alone`]): the worktree's folder no longer at its path (a
/// file at its root included), a folder on its way moved or made a link,
/// the file moved, or another name (a hard link) given to it, and it is
/// emptied and taken back ([`Written::undo`]), and the put back refused;
/// on Windows no other process can do any of that while the folders and
/// the file are held. What is at its path already, if it is its archived
/// copy, a file of its own there ([`found_there`]), is [`Back::Found`].
/// A copy that no longer has that SHA-256 is not written (#724): it would
/// pass for the original. On any failure, what was made is taken back, and what of it stays is
/// said.
pub(super) fn write_back(
    into: Root,
    rel: &str,
    copy: &Path,
    sha256: &str,
) -> std::result::Result<Back, NotBack> {
    let (folders, name) = folder::names(rel).map_err(NotBack::Cannot)?;
    // The copy first: missing, nothing in the worktree changes. What is
    // checked is what is written, not the copy read again.
    let content = std::fs::read(copy).map_err(|e| NotBack::Cannot(e.to_string()))?;
    let way = Way::down(into, &folders)?;
    meanwhile("walked");
    match way.last().look(name) {
        Ok(None) => {}
        Ok(Some(_)) => return there_already(way, name, sha256),
        Err(e) => return Err(back_out(way, e.to_string())),
    }
    // Only now: the file as archived, there already, is put back whatever
    // became of the copy.
    if sha256_hex(&content) != sha256 {
        let why = format!(
            "the archived copy at {} changed since it was archived (checksum)",
            copy.display()
        );
        return Err(back_out(way, why));
    }
    let (temp, file) = match way.last().create() {
        Ok(made) => made,
        Err(e) => return Err(back_out(way, e.to_string())),
    };
    let written = Written {
        at: way.at().join(&temp),
        way,
        file,
        name: temp,
    };
    meanwhile("made");
    let mut written = written.filled(&content)?;
    match written
        .way
        .last()
        .rename(&written.name, &written.file, name)
    {
        Ok(()) => {
            written.name = name.to_os_string();
            written.at = written.way.at().join(name);
        }
        // Its name taken meanwhile: as if something had been there.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let (way, left) = written.unwrite();
            if left.is_empty() {
                return there_already(way, name, sha256);
            }
            let left = what_stays(left);
            let why = format!("its name was taken while it was put back{left}");
            return Err(back_out(way, why));
        }
        Err(e) => {
            return Err(taken(
                written,
                &format!("the file made for it cannot be given its name ({e})"),
                true,
            ));
        }
    }
    meanwhile("named");
    if let Err(why) = written.alone() {
        return Err(taken(written, &why, true));
    }
    Ok(Back::Written(written))
}

/// Something is at the path already: its archived copy ([`found_there`]),
/// [`Back::Found`], or anything else, not overwritten. The folders made,
/// if any, are taken back.
fn there_already(way: Way, name: &OsStr, sha256: &str) -> std::result::Result<Back, NotBack> {
    let found = found_there(&way, name, sha256);
    way.unmake();
    if found {
        Ok(Back::Found)
    } else {
        Err(NotBack::There)
    }
}

/// The put back refused because `why`, with no file made or left: the folders
/// made for it are taken back, and what stays of them is said.
fn back_out(way: Way, why: String) -> NotBack {
    NotBack::Cannot(why + &what_stays(way.unmake()))
}

/// The put back refused because `why`, and what was made taken back
/// ([`Written::undo`]); `wrote`: whether the copy went into the file.
fn taken(written: Written, why: &str, wrote: bool) -> NotBack {
    let left = written.undo();
    let done = match (wrote, left.is_empty()) {
        (false, true) => "nothing was written in the file made for it, which is taken back",
        (false, false) => "nothing was written in the file made for it",
        (true, true) => "the file made for it is emptied and taken back",
        (true, false) => "the file made for it is emptied",
    };
    NotBack::Cannot(format!("{why}; {done}{left}"))
}

/// Whether the entry at `name`, in the last folder of `way`, where a file
/// goes back, is its archived copy already (#421): a file of its own (not
/// a link, no other name: a hard link to the copy in the archive would
/// share every later edit with it) with the content of SHA-256 `sha256`,
/// read by the open file, and still that file, at that name, once read,
/// on the way still in place. On Windows it is held shared only for
/// reading, so nobody changes, moves or deletes it while it is read.
fn found_there(way: &Way, name: &OsStr, sha256: &str) -> bool {
    let dir = way.last();
    let Ok(Some(mut file)) = dir.read(name) else {
        return false;
    };
    let Ok(seen) = Meta::of(&file) else {
        return false;
    };
    if seen.kind != Kind::File || seen.links != 1 {
        return false;
    }
    let mut content = Vec::new();
    if std::io::Read::read_to_end(&mut file, &mut content).is_err()
        || sha256_hex(&content) != sha256
    {
        return false;
    }
    matches!(dir.look(name), Ok(Some(now)) if now.id == seen.id && now.links == 1) && way.in_place()
}

impl Store {
    /// Puts archived file `id` back at its path in the worktree it was
    /// archived from (documentation for people, or a mistake), whichever
    /// worktree `root`, the one asking, is (#421); into `root` when the
    /// row does not say (archived before v28) or that worktree is gone, as
    /// `git worktree list` read in `root` says; refused when that cannot
    /// be told (git failing, a worktree git would prune with a folder made
    /// again where it was, a folder there that is not its checkout, a
    /// locked one with no folder, a link where it was, a folder that cannot
    /// be read). Refused if a file is there now, or a link, even one
    /// pointing nowhere, or if a folder on the way is a link (symbolic, or
    /// a junction): the copy would be written where it points. The file
    /// goes in by the folders held open, and a change on its way while it
    /// goes back (a folder moved or made a link, another name given to the
    /// file) refuses it, the file emptied and taken back (see the module
    /// docs). The archived copy itself there, a file of its own (left by a
    /// put back that could not finish, or not yet taken out by the scan
    /// that recorded it), is taken as put back, and the answer says so: the
    /// scan takes its file out under the same lock, the rows read again, and
    /// leaves a file put back meanwhile where it is, by this row or by
    /// another of its path and content, a second scan's (`take_out`, #474).
    /// An archived copy that no longer matches its checksum is refused, as
    /// it is when read (#724), and the error says where it is.
    /// The row and the file change together (#415): the row is updated in a
    /// transaction that takes the database first, reads the status again
    /// under it (another put back of the row, from another worktree or
    /// process, may have gone first) and commits once the file is back,
    /// created new, and a failure undoes both, saying what of the file
    /// stays if it cannot be taken back. A converted file keeps what it
    /// became (#348):
    /// `note`, why it goes back, comes after the note of the conversion,
    /// which stays, as do when and by which session it was converted. A
    /// pending file, put back before its conversion, hands it to its first
    /// duplicate still archived, in the same transaction (`hand_over`,
    /// #474). Returns where it went: the path, and the worktree when it is
    /// not `root`; then, when a duplicate took its place, which one is now
    /// the copy to convert.
    pub fn md_restore(
        &mut self,
        root: &Path,
        archive_root: &Path,
        id: i64,
        note: Option<&str>,
    ) -> Result<String> {
        crate::secrets::refuse_opt("the note", note)?;
        let f = self.md_restorable(id)?;
        // Before the transaction: git runs here, not with the database
        // taken. The worktree of a row never changes. Its folder comes
        // held: what is written goes into the one checked.
        let (into, said) = home(root, &f)
            .map_err(|why| Error::invalid(format!("md #{id}: {why}; still archived")))?;
        meanwhile("home");
        // Immediate: a busy database fails here, before the file is back,
        // and two put backs take turns from here on.
        let tx = md_lock(self.connection())?;
        let was = mark_restored(&tx, id, note, self.actor().session_id)?;
        // Before the file moves: a failure here leaves the worktree as it
        // is, and one after it undoes this too.
        let heir = if was == MdStatus::Pending {
            hand_over(&tx, id)?
        } else {
            None
        };
        let copy = archive_root.join(&f.archive_path);
        let written = match write_back(into, &f.path, &copy, &f.sha256) {
            Ok(Back::Written(w)) => Some(w),
            Ok(Back::Found) => None,
            Err(NotBack::There) => {
                return Err(Error::invalid(format!(
                    "md #{id}: {} exists again{said}; not overwritten",
                    f.path
                )));
            }
            Err(NotBack::Cannot(why)) => {
                return Err(Error::invalid(format!(
                    "md #{id}: cannot put {} back{said} ({why}); still archived",
                    f.path
                )));
            }
        };
        let found = if written.is_none() {
            " (it was there already, as archived)"
        } else {
            ""
        };
        if let Err(e) = tx.commit() {
            let left = written.map(Written::undo).unwrap_or_default();
            if left.is_empty() {
                return Err(e.into());
            }
            return Err(Error::invalid(format!(
                "md #{id}: {e}{left}; still archived"
            )));
        }
        let heir = heir
            .map(|(h, path)| {
                format!("; md #{h} {path}, archived as its duplicate, is now the copy to convert")
            })
            .unwrap_or_default();
        Ok(format!("{}{said}{found}{heir}", f.path))
    }

    /// Archived file `id`, refused unless it can go back to a worktree.
    fn md_restorable(&self, id: i64) -> Result<MdFile> {
        let f = self.md_file(id)?;
        if f.status == MdStatus::Restored {
            return Err(already_back(id));
        }
        if f.is_memory() {
            return Err(Error::invalid(format!(
                "md #{id} is a copy of Claude Code's auto memory: the original never left {}, so \
                 there is nothing to put back; close it with md_done and a note",
                f.path
            )));
        }
        Ok(f)
    }
}

/// Records in `tx`, the transaction of its put back, that file `id` goes back
/// to a worktree, by `session` and because of `note`. What it was is read under
/// the lock, and returned: it may have been converted since it was read, or put
/// back by another, which is refused.
fn mark_restored(
    tx: &Connection,
    id: i64,
    note: Option<&str>,
    session: Option<i64>,
) -> Result<MdStatus> {
    let was: MdStatus = tx.query_row("SELECT status FROM md_files WHERE id = ?1", [id], |r| {
        r.get(0)
    })?;
    if was == MdStatus::Restored {
        return Err(already_back(id));
    }
    // Old values on the right, whatever the order: a converted row keeps its
    // note, its date and its session (#348).
    tx.execute(
        "UPDATE md_files
            SET status = 'restored',
                note = CASE WHEN ?1 IS NULL OR ?1 = note THEN note
                            WHEN note IS NULL THEN ?1
                            ELSE note || '; put back: ' || ?1 END,
                session_id = CASE WHEN status = 'converted' THEN session_id
                                  ELSE ?2 END,
                done_at = CASE WHEN status = 'converted' THEN done_at
                               ELSE strftime('%Y-%m-%dT%H:%M:%SZ','now') END
          WHERE id = ?3",
        params![note.map(str::trim).filter(|n| !n.is_empty()), session, id],
    )?;
    Ok(was)
}

fn already_back(id: i64) -> Error {
    Error::invalid(format!("md #{id} was already put back"))
}

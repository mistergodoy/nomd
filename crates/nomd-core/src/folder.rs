//! A folder held open, and what is done in it one name at a time, relative to
//! it (#421): an archived file put back ([`crate::mdarchive`]) goes into the
//! worktree this way, and a file archived leaves it this way (#643), never by
//! a path from the root, which another process could change on the way.
//!
//! On Unix, `openat` and its kin (`rustix`, which keeps `unsafe` out of
//! nomd-core); on Windows, `NtCreateFile` relative to a folder's handle,
//! and the calls by handle of nomd-win. What is at a name is opened as
//! itself: a symbolic link or a junction there is never followed
//! ([`Sub::Link`], [`Kind::Link`]).
//!
//! What holding gives is not the same on both:
//!
//! - **Windows**: a folder held ([`Folder::open`], [`Folder::sub`],
//!   [`Folder::make`]) is not shared for deleting, so while it is open nobody
//!   renames, moves or deletes it, nor a folder above it (Windows does not
//!   rename a folder with something open below it); a file made
//!   ([`Folder::create`]) is shared with nobody, so no other process opens it
//!   to read it, write in it or move it. Another name (a hard link) can still
//!   be given to it, which its link count ([`Meta::links`]) tells. A folder is
//!   made and opened in one step, and what was made, or is held to be taken
//!   away ([`Folder::take`]), is removed by its handle ([`Folder::remove`]):
//!   that one, never what is at its name.
//! - **Unix**: nothing keeps another process from moving a folder held, or
//!   from linking or moving a file made. What is held is which one it is
//!   ([`Id`]), and that is checked by name from the folder above
//!   ([`Folder::look`]), or for the first one by its path ([`Meta::at`]). A
//!   folder made is made under a fresh name and given its own by a rename that
//!   replaces nothing ([`Folder::make`]), so the one opened is the one made.
//!   Removing goes by the name in the folder held, once what is there is
//!   checked to be the one held: a swap in between, by a process that knows
//!   the name, is a window no Unix call closes (`unlinkat` has no "only if it
//!   is this one").

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::{Component, Path};

/// Which file or folder an entry is, by whatever name or link it is
/// reached: its device and inode; on Windows its volume and its 128-bit id
/// (#421).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Id(u64, u128);

/// What an entry is, itself (a link not followed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Folder,
    File,
    /// A symbolic link or, on Windows, a junction.
    Link,
    /// Anything else (a socket, a device): only Unix tells.
    #[cfg_attr(windows, allow(dead_code))]
    Other,
}

/// What an entry is, which one, and how many names it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Meta {
    pub id: Id,
    /// Its names: more than one when a hard link was made to it.
    pub links: u64,
    pub kind: Kind,
}

/// What [`Folder::sub`] found at a name.
pub(crate) enum Sub {
    /// A folder, held.
    Folder(Folder),
    Missing,
    /// A symbolic link or a junction, to a folder or not.
    Link,
    NotFolder,
}

/// What [`Folder::follow`] found a name leads to.
pub(crate) enum Reached {
    /// A folder: which one.
    Folder(Id),
    /// A file, open to read.
    File(File),
    /// Anything else (a FIFO, a device, a socket): not read.
    Other,
}

/// What [`Folder::remove`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Removed {
    Done,
    /// Nothing at the name: the one held was moved away, and stays where it
    /// went. Only on Unix: on Windows it cannot move while it is held.
    #[cfg_attr(windows, allow(dead_code))]
    Moved,
    /// Another entry at the name, left as it is: the one held was moved away,
    /// and stays where it went. Only on Unix, as [`Removed::Moved`].
    #[cfg_attr(windows, allow(dead_code))]
    Replaced,
}

/// A folder held open.
pub(crate) struct Folder(File);

/// How many fresh names [`Folder::create`] and [`Folder::make`] try, and
/// the archive for the folder of a copy (#474).
pub(crate) const TRIES: usize = 16;

/// 16 hex digits of a hash keyed at random, of the process, a count and
/// the time: for a name no one else has, made with what refuses a name
/// taken, and another tried if it was.
pub(crate) fn random_hex() -> String {
    use std::hash::{BuildHasher, RandomState};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let n = RandomState::new().hash_one((
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now(),
    ));
    format!("{n:016x}")
}

/// A name no one else has, for what is made before it gets its own: a dot
/// first (hidden on Unix), then [`random_hex`]. A put back stopped halfway
/// (the process killed) may leave one beside where the file goes.
fn fresh() -> OsString {
    format!(".nomd-put-back-{}", random_hex()).into()
}

/// The folders of `rel`, a path relative to the worktree, and its last name;
/// `Err` says why when it could lead out of it.
pub(crate) fn names(rel: &str) -> Result<(Vec<&OsStr>, &OsStr), String> {
    let mut names = Vec::new();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(n) => names.push(n),
            _ => return Err("not a path inside the worktree".to_owned()),
        }
    }
    let name = names.pop().ok_or("no path")?;
    Ok((names, name))
}

impl Id {
    /// Of what `path` leads to, links followed.
    pub(crate) fn of_path(path: &Path) -> io::Result<Id> {
        sys::id_of_path(path)
    }
}

impl Meta {
    /// Of the open `file` (or folder).
    pub(crate) fn of(file: &File) -> io::Result<Meta> {
        sys::meta(file)
    }

    /// Of what is at `path` itself: a link there is not followed, the
    /// folders above it are. `None` when nothing is there (nor a way to it).
    pub(crate) fn at(path: &Path) -> io::Result<Option<Meta>> {
        sys::at(path)
    }
}

impl Folder {
    /// The folder at `path`, held: a link there (symbolic, or a junction)
    /// is not followed (`NotADirectory`, or on Unix the system's error for
    /// a link), the folders above it are, as the worktree's path, given by
    /// git or the caller, leads there.
    pub(crate) fn open(path: &Path) -> io::Result<Folder> {
        let folder = Folder(sys::open(path)?);
        if folder.meta()?.kind != Kind::Folder {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(folder)
    }

    /// What the folder is.
    pub(crate) fn meta(&self) -> io::Result<Meta> {
        Meta::of(&self.0)
    }

    /// What is at `name`, itself: `None` when nothing is.
    pub(crate) fn look(&self, name: &OsStr) -> io::Result<Option<Meta>> {
        sys::look(&self.0, name)
    }

    /// The folder at `name`, held, or what is there instead.
    pub(crate) fn sub(&self, name: &OsStr) -> io::Result<Sub> {
        let e = match sys::sub(&self.0, name) {
            Ok(f) => return Ok(Sub::Folder(Folder(f))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Sub::Missing),
            Err(e) => e,
        };
        // What it is, for what is said: a link, or no folder.
        Ok(match self.look(name)? {
            None => Sub::Missing,
            Some(m) if m.kind == Kind::Link => Sub::Link,
            Some(m) if m.kind != Kind::Folder => Sub::NotFolder,
            Some(_) => return Err(e),
        })
    }

    /// A new folder at `name`, held: the one made, never one another
    /// process put there (`AlreadyExists` when anything is there).
    pub(crate) fn make(&self, name: &OsStr) -> io::Result<Folder> {
        sys::make(self, name).map(Folder)
    }

    /// A new file under a fresh name, open to read and write, with that
    /// name.
    pub(crate) fn create(&self) -> io::Result<(OsString, File)> {
        for _ in 0..TRIES {
            let name = fresh();
            match sys::create(&self.0, &name) {
                Ok(file) => return Ok((name, file)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no fresh name for the file",
        ))
    }

    /// The file at `name`, open to read, if it is a file of its own: not a
    /// link, not a folder. On Windows shared only for reading, so nobody
    /// writes in it, moves it or deletes it while it is open.
    pub(crate) fn read(&self, name: &OsStr) -> io::Result<Option<File>> {
        sys::read(self, name)
    }

    /// The file at `name`, open to read and to take away
    /// ([`Folder::remove`]), if it is a file of its own, as
    /// [`Folder::read`] gives it (#643). On Windows nobody writes in it,
    /// moves it or deletes it from here to its removal.
    pub(crate) fn take(&self, name: &OsStr) -> io::Result<Option<File>> {
        sys::take(self, name)
    }

    /// Takes away the symbolic link at `name` here, itself; `false`, and
    /// nothing done, when what is there is no link (#643).
    pub(crate) fn unlink(&self, name: &OsStr) -> io::Result<bool> {
        sys::unlink(self, name)
    }

    /// What `name` here leads to, a link there followed, as git follows a
    /// `.git` that is a link (#421): a folder, a file open to read, or
    /// anything else, which is not read. A FIFO or a device it leads to is
    /// looked at, not opened, and one put there in between is not waited on
    /// (opened without waiting, and its kind told by what was opened).
    /// `None` when nothing is there, or a link that leads nowhere. `path`
    /// is the entry's path, by which Windows opens it (the folder held does
    /// not move meanwhile, nor one above it); Unix opens it by its name in
    /// the folder held.
    pub(crate) fn follow(&self, name: &OsStr, path: &Path) -> io::Result<Option<Reached>> {
        sys::follow(&self.0, name, path)
    }

    /// Gives `file`, made here ([`Folder::create`]) under `from`, the name
    /// `to`, if nothing has it (`AlreadyExists` otherwise): never in place
    /// of what another process put there.
    pub(crate) fn rename(&self, from: &OsStr, file: &File, to: &OsStr) -> io::Result<()> {
        sys::rename(&self.0, from, file, to)
    }

    /// Takes away `held`, a file held open at `name` here: one made here
    /// ([`Folder::create`]), or one to be taken away ([`Folder::take`]).
    /// Windows: by its handle, that one wherever it is. Unix: by its name
    /// here, once what is there is checked to be it.
    pub(crate) fn remove(&self, name: &OsStr, held: &File) -> io::Result<Removed> {
        sys::remove(&self.0, name, held)
    }

    /// Takes away `made`, a folder made at `name` here ([`Folder::make`]), as
    /// [`Folder::remove`] a file, only when empty ([`not_empty`]), and closes
    /// it (on Windows, a folder deleted while open may stay until its last
    /// handle closes, and the one above is not empty until then).
    pub(crate) fn unmake(&self, name: &OsStr, made: Folder) -> io::Result<Removed> {
        sys::remove(&self.0, name, &made.0)
    }
}

/// Whether `e` says that a folder to take away is not empty:
/// `DirectoryNotEmpty`, or on some Unix `AlreadyExists`.
pub(crate) fn not_empty(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::AlreadyExists
    )
}

#[cfg(unix)]
mod sys {
    use super::{Folder, Id, Kind, Meta, Reached, Removed, TRIES, fresh};
    use rustix::fs::{AtFlags, FileType, Mode, OFlags};
    use rustix::io::Errno;
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::path::Path;

    fn meta_of(st: &rustix::fs::Stat) -> Meta {
        // The field types differ between systems (`dev_t` is an `i32` on
        // macOS): read as std's `MetadataExt` reads them.
        #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
        let (dev, ino, links) = (st.st_dev as u64, st.st_ino as u64, st.st_nlink as u64);
        let kind = match FileType::from_raw_mode(st.st_mode) {
            FileType::Directory => Kind::Folder,
            FileType::RegularFile => Kind::File,
            FileType::Symlink => Kind::Link,
            _ => Kind::Other,
        };
        Meta {
            id: Id(dev, u128::from(ino)),
            links,
            kind,
        }
    }

    pub(super) fn id_of_path(path: &Path) -> io::Result<Id> {
        Ok(meta_of(&rustix::fs::stat(path)?).id)
    }

    pub(super) fn meta(file: &File) -> io::Result<Meta> {
        Ok(meta_of(&rustix::fs::fstat(file)?))
    }

    pub(super) fn at(path: &Path) -> io::Result<Option<Meta>> {
        match rustix::fs::lstat(path) {
            Ok(st) => Ok(Some(meta_of(&st))),
            Err(Errno::NOENT | Errno::NOTDIR) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Never through a link there (`O_NOFOLLOW`), as [`sub`].
    pub(super) fn open(path: &Path) -> io::Result<File> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(rustix::fs::open(path, flags, Mode::empty())?.into())
    }

    pub(super) fn look(dir: &File, name: &OsStr) -> io::Result<Option<Meta>> {
        match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => Ok(Some(meta_of(&st))),
            Err(Errno::NOENT) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// A folder there, never through a link (`O_NOFOLLOW`: `ELOOP`, or
    /// `EMLINK` on FreeBSD), never a file (`O_DIRECTORY`: `ENOTDIR`).
    pub(super) fn sub(dir: &File, name: &OsStr) -> io::Result<File> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(rustix::fs::openat(dir, name, flags, Mode::empty())?.into())
    }

    /// Where renaming without replacing is not supported here.
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    fn unsupported(e: Errno) -> bool {
        [Errno::INVAL, Errno::NOSYS, Errno::OPNOTSUPP, Errno::NOTSUP].contains(&e)
    }

    /// Made under a fresh name (no one else knows it, so the folder opened
    /// by it is the one made), then given `name` by a rename that replaces
    /// nothing; where the system has no such rename, made under `name`.
    pub(super) fn make(up: &Folder, name: &OsStr) -> io::Result<File> {
        let dir = &up.0;
        let all = Mode::RWXU | Mode::RWXG | Mode::RWXO;
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        {
            use rustix::fs::RenameFlags;
            let mut made = None;
            for _ in 0..TRIES {
                let temp = fresh();
                match rustix::fs::mkdirat(dir, &temp, all) {
                    Ok(()) => {
                        made = Some(temp);
                        break;
                    }
                    Err(Errno::EXIST) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            let temp = made.ok_or_else(|| {
                io::Error::new(io::ErrorKind::AlreadyExists, "no fresh name for the folder")
            })?;
            let folder = match sub(dir, &temp) {
                Ok(f) => f,
                Err(e) => {
                    let _ = rustix::fs::unlinkat(dir, &temp, AtFlags::REMOVEDIR);
                    return Err(e);
                }
            };
            match rustix::fs::renameat_with(dir, &temp, dir, name, RenameFlags::NOREPLACE) {
                Ok(()) => return Ok(folder),
                Err(e) => {
                    let _ = remove(dir, &temp, &folder);
                    if !unsupported(e) {
                        return Err(e.into());
                    }
                }
            }
        }
        rustix::fs::mkdirat(dir, name, all)?;
        sub(dir, name)
    }

    pub(super) fn create(dir: &File, name: &OsStr) -> io::Result<File> {
        // `O_EXCL` with `O_CREAT`: nothing there, a link pointing nowhere
        // included, which is not followed.
        let flags =
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let rw = Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::WGRP | Mode::ROTH | Mode::WOTH;
        Ok(rustix::fs::openat(dir, name, flags, rw)?.into())
    }

    pub(super) fn read(up: &Folder, name: &OsStr) -> io::Result<Option<File>> {
        // Looked at first: a FIFO or a device there is not opened.
        let Some(seen) = up.look(name)? else {
            return Ok(None);
        };
        if seen.kind != Kind::File {
            return Ok(None);
        }
        let flags =
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK;
        let file: File = match rustix::fs::openat(&up.0, name, flags, Mode::empty()) {
            Ok(fd) => fd.into(),
            Err(Errno::NOENT | Errno::LOOP | Errno::MLINK) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let now = meta(&file)?;
        Ok((now.kind == Kind::File && now.id == seen.id).then_some(file))
    }

    pub(super) fn take(up: &Folder, name: &OsStr) -> io::Result<Option<File>> {
        read(up, name)
    }

    /// Looked at, then unlinked: another link put there in between goes
    /// in its place, and a folder does not.
    pub(super) fn unlink(up: &Folder, name: &OsStr) -> io::Result<bool> {
        if up.look(name)?.is_none_or(|m| m.kind != Kind::Link) {
            return Ok(false);
        }
        rustix::fs::unlinkat(&up.0, name, AtFlags::empty())?;
        Ok(true)
    }

    /// Looked at first, the link followed (`statat` without
    /// `AT_SYMLINK_NOFOLLOW`): only a file is opened, and without waiting
    /// (`O_NONBLOCK`, so a FIFO put there in between does not hang it);
    /// what was opened must be a file, the one looked at.
    pub(super) fn follow(dir: &File, name: &OsStr, _: &Path) -> io::Result<Option<Reached>> {
        let seen = match rustix::fs::statat(dir, name, AtFlags::empty()) {
            Ok(st) => meta_of(&st),
            Err(Errno::NOENT) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        match seen.kind {
            Kind::Folder => return Ok(Some(Reached::Folder(seen.id))),
            Kind::File => {}
            Kind::Link | Kind::Other => return Ok(Some(Reached::Other)),
        }
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK;
        let file: File = match rustix::fs::openat(dir, name, flags, Mode::empty()) {
            Ok(fd) => fd.into(),
            Err(Errno::NOENT) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let now = meta(&file)?;
        Ok(Some(if now.kind == Kind::File && now.id == seen.id {
            Reached::File(file)
        } else {
            Reached::Other
        }))
    }

    pub(super) fn rename(dir: &File, from: &OsStr, file: &File, to: &OsStr) -> io::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        {
            use rustix::fs::RenameFlags;
            match rustix::fs::renameat_with(dir, from, dir, to, RenameFlags::NOREPLACE) {
                Ok(()) => return Ok(()),
                Err(e) if !unsupported(e) => return Err(e.into()),
                Err(_) => {}
            }
        }
        // A second name, which fails if taken, then the first one goes.
        // If it cannot, the second goes again (once checked to be the
        // file), so the file is not left under its own name too, where
        // taking it back (by the first) would leave it empty.
        rustix::fs::linkat(dir, from, dir, to, AtFlags::empty())?;
        if let Err(e) = rustix::fs::unlinkat(dir, from, AtFlags::empty()) {
            let _ = remove(dir, to, file);
            return Err(e.into());
        }
        Ok(())
    }

    pub(super) fn remove(dir: &File, name: &OsStr, held: &File) -> io::Result<Removed> {
        let mine = meta(held)?;
        match look(dir, name)? {
            None => Ok(Removed::Moved),
            Some(there) if there.id != mine.id => Ok(Removed::Replaced),
            Some(there) => {
                let flags = if there.kind == Kind::Folder {
                    AtFlags::REMOVEDIR
                } else {
                    AtFlags::empty()
                };
                rustix::fs::unlinkat(dir, name, flags)?;
                Ok(Removed::Done)
            }
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::{Folder, Id, Kind, Meta, Reached, Removed};
    use crate::location::absent;
    use nomd_win::At;
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    const FILE_LIST_DIRECTORY: u32 = 0x1;
    const FILE_TRAVERSE: u32 = 0x20;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_SHARE_DELETE: u32 = 0x4;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    fn meta_of(i: nomd_win::Info) -> Meta {
        let kind = if i.link {
            Kind::Link
        } else if i.folder {
            Kind::Folder
        } else {
            Kind::File
        };
        Meta {
            id: Id(i.volume, i.id),
            links: u64::from(i.links),
            kind,
        }
    }

    pub(super) fn id_of_path(path: &Path) -> io::Result<Id> {
        let entry = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        Ok(meta(&entry)?.id)
    }

    pub(super) fn meta(file: &File) -> io::Result<Meta> {
        Ok(meta_of(nomd_win::info(file)?))
    }

    /// Shared every way, as [`At::Entry`]: it stands in nobody's way.
    pub(super) fn at(path: &Path) -> io::Result<Option<Meta>> {
        let entry = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path);
        match entry {
            Ok(entry) => Ok(Some(meta(&entry)?)),
            Err(e) if absent(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Held as [`At::Folder`] holds one: not shared for deleting, and the
    /// entry itself, a junction or a symbolic link there not followed
    /// ([`super::Folder::open`] refuses one).
    pub(super) fn open(path: &Path) -> io::Result<File> {
        std::fs::OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    pub(super) fn look(dir: &File, name: &OsStr) -> io::Result<Option<Meta>> {
        match nomd_win::open_at(dir, name, At::Entry) {
            Ok(entry) => Ok(Some(meta(&entry)?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub(super) fn sub(dir: &File, name: &OsStr) -> io::Result<File> {
        let folder = nomd_win::open_at(dir, name, At::Folder)?;
        match meta(&folder)?.kind {
            Kind::Folder => Ok(folder),
            _ => Err(io::ErrorKind::NotADirectory.into()),
        }
    }

    pub(super) fn make(up: &Folder, name: &OsStr) -> io::Result<File> {
        nomd_win::open_at(&up.0, name, At::NewFolder)
    }

    pub(super) fn create(dir: &File, name: &OsStr) -> io::Result<File> {
        nomd_win::open_at(dir, name, At::NewFile)
    }

    /// The entry at `name` opened as `at`, if it is of `kind`.
    fn there(up: &Folder, name: &OsStr, at: At, kind: Kind) -> io::Result<Option<File>> {
        let file = match nomd_win::open_at(&up.0, name, at) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok((meta(&file)?.kind == kind).then_some(file))
    }

    pub(super) fn read(up: &Folder, name: &OsStr) -> io::Result<Option<File>> {
        there(up, name, At::File, Kind::File)
    }

    pub(super) fn take(up: &Folder, name: &OsStr) -> io::Result<Option<File>> {
        there(up, name, At::FileToDelete, Kind::File)
    }

    pub(super) fn unlink(up: &Folder, name: &OsStr) -> io::Result<bool> {
        match there(up, name, At::FileToDelete, Kind::Link)? {
            Some(link) => nomd_win::delete(&link).map(|()| true),
            None => Ok(false),
        }
    }

    /// By its path, the link followed, shared every way as
    /// [`std::fs::read`] opens it; what was opened tells what it is. A
    /// Windows file system holds no FIFO.
    pub(super) fn follow(_: &File, _: &OsStr, path: &Path) -> io::Result<Option<Reached>> {
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if absent(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        let now = meta(&file)?;
        Ok(Some(match now.kind {
            Kind::Folder => Reached::Folder(now.id),
            Kind::File => Reached::File(file),
            Kind::Link | Kind::Other => Reached::Other,
        }))
    }

    pub(super) fn rename(dir: &File, _: &OsStr, file: &File, to: &OsStr) -> io::Result<()> {
        nomd_win::rename_at(file, dir, to)
    }

    pub(super) fn remove(_: &File, _: &OsStr, held: &File) -> io::Result<Removed> {
        nomd_win::delete(held)?;
        Ok(Removed::Done)
    }
}

//! Which worktree a file goes back into: what the one it was archived from is
//! now, as the repository and the disk say.
//!
//! **Worktrees** (#421): the database, and so the archive and the
//! inventory, is one for every worktree (#12), and the start of a session
//! in any of them says what is pending, so a file archived in one is
//! converted, and may be asked back, from another. Its path is relative
//! to the worktree the scan ran in, and its row keeps that worktree's
//! root: put back, it goes into that one, whichever asks, and the answer
//! names it. Into the one asking only when the row does not say (archived
//! before v28) or that worktree is gone (removed, or moved, and then the
//! one asking is most likely where it went). Gone is what the repository
//! of the one asking says: a worktree `git worktree list` no longer gives
//! there, or gives as one to prune with nothing at its path. Still there
//! is a record of it and its checkout at its path: what git reads in the
//! folder leads to that record, and the record names back the folder's
//! own `.git` (not the file it leads to: a link to another worktree's
//! `.git`, a hard link or a copy of it lead to that one's record, which
//! names that one's). When that cannot be told (git on disk that does not
//! answer, a folder made again where one to prune was, a folder there
//! that is not its checkout, a locked one with no folder, a link where it
//! was, a folder that cannot be read), the file stays archived. Not
//! refused when asked from another worktree: the agent converting in one,
//! whose `md_done` with `keep` runs there, would have no way left to put
//! the file back where the user wants it.

use std::path::{Path, PathBuf};

use super::{MdFile, meanwhile};
use crate::folder::{self, Folder, Id, Kind, Meta};
use crate::git;

/// Where archived file `f` goes back when the worktree at `root` asks for
/// it (#421), and what the answer adds to its path when that is not
/// `root`. The inventory is one for every worktree, as the database is
/// (#12), and `f.path` is relative to the worktree it was archived from:
/// into that one, from whichever worktree it is asked. Into `root` when
/// the row does not say (archived before v28), when that worktree is
/// `root` itself (written the same, or another way, a folder and not a
/// link left where it was), or when it is gone ([`Origin::Gone`]):
/// removed, or moved (`git worktree move`), and then the one asking is
/// most likely where it went. `Err`, saying why, when whether it is gone
/// cannot be told ([`Origin::Unknown`]): the file stays archived rather
/// than go into the wrong checkout.
///
/// The folder it goes into comes held ([`Root`]), never as a path to open
/// again: the worktree it was archived from is held before anything is
/// checked of it, and what [`origin`] checks is read by the folder held,
/// which is the one [`write_back`](super::put_back::write_back) writes in. Along with it, what is said
/// of where it went; `Err` says why it cannot go back.
pub(super) fn home(root: &Path, f: &MdFile) -> std::result::Result<(Root, String), String> {
    let asking = |said: String| match Root::open(root) {
        Ok(held) => Ok((held, said)),
        Err(e) => Err(format!(
            "cannot put {} back{said} ({})",
            f.path,
            unheld(root, &e)
        )),
    };
    let Some(from) = f.worktree.as_deref().map(Path::new) else {
        return asking(String::new());
    };
    if from == root {
        return asking(String::new());
    }
    let entry = match Entry::at(from) {
        // The one asking, written another way. A link where it was, even
        // one to `root`, is not it: git's record says what it is.
        Entry::Folder(held) if Id::of_path(root).is_ok_and(|id| id == held.id) => {
            return Ok((held, String::new()));
        }
        entry => entry,
    };
    meanwhile("held");
    match (origin(root, from, &entry), entry) {
        (Origin::Here, Entry::Folder(held)) => {
            let said = format!(" in {}, where it was archived from", from.display());
            Ok((held, said))
        }
        (Origin::Gone, _) => asking(format!(
            " in {} ({}, where it was archived from, is gone)",
            root.display(),
            from.display()
        )),
        (Origin::Unknown(why), _) => Err(format!(
            "cannot tell whether {}, where it was archived from, is still a worktree of \
             this repository ({why})",
            from.display()
        )),
        // Here is only for a folder held ([`listed`], [`outside_git`]).
        (Origin::Here, _) => Err(format!(
            "cannot tell whether {}, where it was archived from, is still a worktree of \
             this repository (its folder is not held)",
            from.display()
        )),
    }
}

/// The folder of the worktree a file goes back into, held open from the
/// moment it is taken for that one ([`home`]) to the end of the put back
/// (#421): what is checked of it is read by the folder held, and what is
/// written goes into it, never by its path again, which another process
/// could make lead elsewhere meanwhile. Its path stays, for what is said
/// and to check that it still leads to it ([`Root::in_place`]).
pub(super) struct Root {
    pub(super) dir: Folder,
    /// Which folder it is.
    id: Id,
    /// Its path, as git or the caller gives it.
    pub(super) at: PathBuf,
}

impl Root {
    /// The folder at `at`, held; a link there (symbolic, or a junction) is
    /// not followed ([`Folder::open`]).
    pub(super) fn open(at: &Path) -> std::io::Result<Root> {
        let dir = Folder::open(at)?;
        let id = dir.meta()?.id;
        Ok(Root {
            dir,
            id,
            at: at.to_path_buf(),
        })
    }

    /// Whether its path still leads to it: the folder there, not a link,
    /// is the one held ([`Id`]). On Windows nobody moves it while it is
    /// held; on Unix it can be moved, a folder above it too, or a link put
    /// where it was, and what is written in it would then be elsewhere.
    pub(super) fn in_place(&self) -> bool {
        matches!(Meta::at(&self.at), Ok(Some(m)) if m.kind == Kind::Folder && m.id == self.id)
    }
}

/// Why the folder at `at` cannot be held ([`Root::open`] failed with
/// `e`), for what is said.
fn unheld(at: &Path, e: &std::io::Error) -> String {
    match Meta::at(at) {
        Ok(Some(m)) if m.kind == Kind::Link => format!(
            "the worktree's folder at {} is a link (symbolic link or junction)",
            at.display()
        ),
        Ok(Some(m)) if m.kind != Kind::Folder => {
            format!("the worktree at {} is not a folder", at.display())
        }
        Ok(None) => format!("the worktree's folder at {} is not there", at.display()),
        _ => format!("the worktree cannot be read ({e})"),
    }
}

/// What the worktree a file was archived from is now, as the one asking
/// sees it ([`origin`]).
#[derive(Debug, PartialEq, Eq)]
enum Origin {
    /// Still a worktree: the file goes back there.
    Here,
    /// Gone (removed, or moved): the file goes into the one asking.
    Gone,
    /// Cannot be told, saying why: the file stays archived.
    Unknown(String),
}

/// What is at the path of the worktree a file was archived from, read
/// without following a link ([`origin`]).
enum Entry {
    /// A folder, held from here on ([`Root`]).
    Folder(Root),
    /// A symbolic link or a junction (left where the folder was), or a
    /// file.
    NoFolder,
    Missing,
    /// It cannot be read: a folder above it closed to this user, say.
    Unreadable(std::io::Error),
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Entry::Folder(held) => write!(f, "Folder({})", held.at.display()),
            Entry::NoFolder => f.write_str("NoFolder"),
            Entry::Missing => f.write_str("Missing"),
            Entry::Unreadable(e) => write!(f, "Unreadable({e})"),
        }
    }
}

impl Entry {
    /// The folder at `dir` held, or what is there instead.
    fn at(dir: &Path) -> Entry {
        let e = match Root::open(dir) {
            Ok(held) => return Entry::Folder(held),
            Err(e) => e,
        };
        match Meta::at(dir) {
            Ok(None) => Entry::Missing,
            Ok(Some(m)) if m.kind != Kind::Folder => Entry::NoFolder,
            // A folder that cannot be opened (closed to this user).
            Ok(Some(_)) => Entry::Unreadable(e),
            Err(e) if is_missing(&e) => Entry::Missing,
            Err(e) => Entry::Unreadable(e),
        }
    }

    /// Why it tells nothing of the worktree, for [`Origin::Unknown`].
    fn unknown(&self) -> Origin {
        Origin::Unknown(match self {
            Entry::Unreadable(e) => format!("its folder cannot be read: {e}"),
            _ => "a link (symbolic link or junction) or a file is where its folder was".into(),
        })
    }
}

/// Whether `e` says there is nothing at the path: neither the entry nor,
/// for a folder above it that is a file, a way to it.
fn is_missing(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

/// What `dir`, the worktree a file was archived from, is now (#421), as
/// the repository of `root`, the one asking, says it, `entry` being what
/// is at its path ([`Entry::at`]). In git, the record `git worktree list`
/// read in `root` has of it is what counts, with what is at its path,
/// which must be its checkout ([`checked_out`]): the same toplevel and git
/// common dir read in `dir` are not enough, since a `.git` file pointing
/// at the repository gives them to any folder. A folder there is read by
/// the folder held, which the record's path must lead to, and which must
/// still be at its path once all is read: else it cannot be told. When
/// git is on disk and does not answer (a `.git` entry in `root`, in `dir`
/// or in a folder above either), it cannot be told: git failing is not
/// being outside git, where any folder would do.
fn origin(root: &Path, dir: &Path, entry: &Entry) -> Origin {
    let origin = match (git::worktree_list(root), git::common_dir(root)) {
        (Some(list), Some(common)) => {
            let found = list.iter().position(|w| match entry {
                Entry::Folder(held) => Id::of_path(&w.path).is_ok_and(|id| id == held.id),
                _ => same_dir(&w.path, dir),
            });
            let checkout = match entry {
                Entry::Folder(held) => checked_out(held, &common, found == Some(0)),
                _ => false,
            };
            listed(found.map(|i| &list[i]), entry, checkout)
        }
        (None, None) if !git_on_disk(root) && !git_on_disk(dir) => outside_git(entry),
        (Some(_), None) => Origin::Unknown(format!(
            "`git rev-parse --git-common-dir` failed in {}",
            root.display()
        )),
        _ => Origin::Unknown(format!("`git worktree list` failed in {}", root.display())),
    };
    match entry {
        Entry::Folder(held) if !held.in_place() => Origin::Unknown(
            "its folder was moved, or something else put at its path, while it was looked at"
                .into(),
        ),
        _ => origin,
    }
}

/// [`origin`] in git, from `w`, the record of the worktree in `git
/// worktree list`, if there is one, `entry`, what is at its path, and
/// `checkout`, whether a folder there is its checkout ([`checked_out`]).
/// Gone only when that is certain: no record of it (moved, removed, or
/// never a worktree), or a record git would prune and nothing at its path
/// (removed by hand). Here with a record git would not prune and its
/// checkout there. Anything else cannot be told: a folder that cannot be
/// read (its record may not have been recognized), a record to prune with
/// a folder made again where it was, a record kept with a folder there
/// that is not its checkout (git never says one locked is to prune) or
/// with nothing there (locked), a link or a file where the folder was.
fn listed(w: Option<&git::Worktree>, entry: &Entry, checkout: bool) -> Origin {
    let Some(w) = w else {
        return match entry {
            Entry::Unreadable(_) => entry.unknown(),
            _ => Origin::Gone,
        };
    };
    let locked = if w.locked { " (locked)" } else { "" };
    match entry {
        Entry::Folder(_) if !w.prunable && checkout => Origin::Here,
        Entry::Missing if w.prunable => Origin::Gone,
        Entry::Folder(_) if w.prunable => Origin::Unknown(
            "git would prune it (its `.git` is gone) and a folder is there again: \
             `git worktree prune` drops it"
                .into(),
        ),
        Entry::Folder(_) => Origin::Unknown(format!(
            "`git worktree list` keeps it{locked}, and the folder at its path is not its \
             checkout: its `.git` does not lead to git's record of it"
        )),
        Entry::Missing => Origin::Unknown(format!(
            "`git worktree list` keeps it{locked}, and its folder is not there"
        )),
        Entry::NoFolder | Entry::Unreadable(_) => entry.unknown(),
    }
}

/// [`origin`] outside git: a folder there is enough, and nothing there is
/// gone.
fn outside_git(entry: &Entry) -> Origin {
    match entry {
        Entry::Folder(_) => Origin::Here,
        Entry::Missing => Origin::Gone,
        Entry::NoFolder | Entry::Unreadable(_) => entry.unknown(),
    }
}

/// Whether the folder `dir`, held, is the checkout of a worktree of the
/// repository whose git common dir is `common` (#421), `main` when its
/// record is the main worktree's: what git reads in it leads to the
/// repository's record of it, and back. The main one: its `.git` is that
/// dir, or a file (`gitdir: <path>`) pointing at it. Another: its `.git`
/// is a file pointing at `<common>/worktrees/<id>`, whose `gitdir` names
/// back this very `.git` ([`names_own`]). `git worktree list` checks none
/// of it for a worktree locked (it never says one is to prune), and for
/// one not locked only that something is at `<dir>/.git`: a folder made
/// again where one was, with no checkout, would pass for it, and so would
/// one whose `.git` leads to another worktree's record.
///
/// The `.git` is read in the folder held, by its name there. A symbolic
/// link (or a junction) as `.git`, which git follows, is followed too
/// ([`Folder::follow`]: only to a file or a folder, never waiting on a
/// FIFO), and it is that link, not what it leads to, that the record must
/// name back.
fn checked_out(dir: &Root, common: &Path, main: bool) -> bool {
    let name = std::ffi::OsStr::new(".git");
    let Ok(Some(entry)) = dir.dir.look(name) else {
        return false;
    };
    let common_is = |id: Id| main && Id::of_path(common).is_ok_and(|c| c == id);
    let mut file = match entry.kind {
        Kind::Folder => return common_is(entry.id),
        Kind::File => match dir.dir.read(name) {
            Ok(Some(file)) if Meta::of(&file).is_ok_and(|m| m.id == entry.id) => file,
            _ => return false,
        },
        Kind::Link => match dir.dir.follow(name, &dir.at.join(name)) {
            Ok(Some(folder::Reached::Folder(id))) => return common_is(id),
            Ok(Some(folder::Reached::File(file))) => file,
            _ => return false,
        },
        Kind::Other => return false,
    };
    let mut text = Vec::new();
    if std::io::Read::read_to_end(&mut file, &mut text).is_err() {
        return false;
    }
    let Some(record) = pointed(text, "gitdir: ", &dir.at) else {
        return false;
    };
    if main {
        return same_dir(&record, common);
    }
    let in_repository = record.parent().is_some_and(|w| {
        w.file_name() == Some(std::ffi::OsStr::new("worktrees"))
            && w.parent().is_some_and(|c| same_dir(c, common))
    });
    in_repository
        && std::fs::read(record.join("gitdir"))
            .ok()
            .and_then(|back| pointed(back, "", &record))
            .is_some_and(|back| names_own(dir, &back, &entry))
}

/// Whether `back`, the `gitdir` of a worktree's record in the repository,
/// names the `.git` of `dir`, the folder held, `entry` being what that is
/// (itself, a link not followed): the entry `.git` in that folder, still
/// the one looked at. Not the file it leads to: a `.git` that is a link to
/// another worktree's, a hard link to it or a copy of it leads to that
/// one's record, whose `gitdir` names that one's `.git`, the same file as
/// what this one leads to (#421, from its 5th review); git, run in `dir`,
/// would take it for that worktree.
fn names_own(dir: &Root, back: &Path, entry: &Meta) -> bool {
    back.file_name() == Some(std::ffi::OsStr::new(".git"))
        && back
            .parent()
            .is_some_and(|up| Id::of_path(up).is_ok_and(|id| id == dir.id))
        && matches!(Meta::at(back), Ok(Some(m)) if m.id == entry.id && m.kind == entry.kind)
}

/// The path written after `prefix` in `text`, the content of a file in
/// the folder `base`, as git reads it: the whole file but the line breaks
/// it ends with (a path may have one inside), taken from `base` when
/// relative (as git writes them with `worktree.useRelativePaths`).
fn pointed(mut text: Vec<u8>, prefix: &str, base: &Path) -> Option<PathBuf> {
    while text.last().is_some_and(|b| matches!(b, b'\n' | b'\r')) {
        text.pop();
    }
    let path = git::path_from_bytes(text.strip_prefix(prefix.as_bytes())?.to_vec());
    Some(base.join(path))
}

/// Whether `dir` is in a git worktree as the disk shows it, without git:
/// a `.git` entry in it or in a folder above (#421).
fn git_on_disk(dir: &Path) -> bool {
    dir.ancestors()
        .any(|d| d.join(".git").symlink_metadata().is_ok())
}

/// Whether `a` and `b` are the same folder, written either way (on
/// Windows git gives `C:/x`, a caller may give `\\?\C:\x`, a short 8.3
/// name may come instead of the long one, #210). When both are there, by
/// which one each leads to ([`Id`]): the file system resolves the names,
/// with its own rules of case (a volume, or on Windows a folder, may tell
/// `Repo` from `repo`). When neither is, by the names: the deepest folder
/// above each that is there, as the disk has it ([`canonical`]), and the
/// rest as written, compared as names compare on the system
/// ([`same_path`]); that only matches git's records of worktrees gone
/// with the one a file came from, where a match can only make a put back
/// refused ([`listed`]), never sent elsewhere.
fn same_dir(a: &Path, b: &Path) -> bool {
    match (Id::of_path(a), Id::of_path(b)) {
        (Ok(x), Ok(y)) => x == y,
        (Err(x), Err(y)) if is_missing(&x) && is_missing(&y) => {
            same_path(&canonical(a), &canonical(b))
        }
        _ => false,
    }
}

/// `p` as the disk has it (`canonicalize`); when it does not exist (or
/// cannot be read), the deepest folder above it that does, as the disk has
/// it, with the rest as written.
pub(super) fn canonical(p: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = p;
    loop {
        if let Ok(c) = std::fs::canonicalize(at) {
            return rest.iter().rev().fold(c, |c, n| c.join(n));
        }
        match (at.parent(), at.file_name()) {
            (Some(up), Some(name)) => {
                rest.push(name);
                at = up;
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// Whether `a` and `b` are the same names, component by component, as
/// names that are not there compare: on Windows and macOS, where volumes
/// are mostly blind to case and Unicode form, case and form apart.
fn same_path(a: &Path, b: &Path) -> bool {
    let names = |p: &Path| {
        p.components()
            .map(|c| fold(c.as_os_str()))
            .collect::<Vec<_>>()
    };
    names(a) == names(b)
}

#[cfg(any(windows, target_vendor = "apple"))]
fn fold(name: &std::ffi::OsStr) -> std::ffi::OsString {
    use unicode_normalization::UnicodeNormalization;
    name.to_string_lossy()
        .nfc()
        .collect::<String>()
        .to_lowercase()
        .into()
}

#[cfg(not(any(windows, target_vendor = "apple")))]
fn fold(name: &std::ffi::OsStr) -> std::ffi::OsString {
    name.to_os_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mdarchive::tests::{folder_link, git, held};
    #[cfg(unix)]
    use crate::process::command;

    /// #421, from its review: the worktree a file came from is gone only
    /// when that is certain, and the file goes into the one asking only
    /// then; it goes back there only when the folder at its path is its
    /// checkout ([`checked_out`]). A folder that cannot be read (closed to
    /// this user), a record git would prune with a folder made again where
    /// it was, a record kept (locked or not) with a folder there that is
    /// not its checkout, or with nothing there, a link where the folder
    /// was: it cannot be told, and the file stays archived.
    #[test]
    fn a_worktree_is_gone_only_when_that_is_certain() {
        let dir = tempfile::tempdir().unwrap();
        let folder = || Entry::Folder(held(dir.path()));
        let w = |prunable: bool, locked: bool| git::Worktree {
            path: "/r/feat".into(),
            branch: None,
            prunable,
            locked,
        };
        let closed = || Entry::Unreadable(std::io::ErrorKind::PermissionDenied.into());
        assert_eq!(
            listed(Some(&w(false, false)), &folder(), true),
            Origin::Here
        );
        assert_eq!(listed(Some(&w(false, true)), &folder(), true), Origin::Here);
        assert_eq!(listed(None, &folder(), false), Origin::Gone);
        assert_eq!(listed(None, &Entry::Missing, false), Origin::Gone);
        assert_eq!(listed(None, &Entry::NoFolder, false), Origin::Gone);
        assert_eq!(
            listed(Some(&w(true, false)), &Entry::Missing, false),
            Origin::Gone
        );
        for (record, entry, why) in [
            (Some(w(false, false)), closed(), "its folder cannot be read"),
            (None, closed(), "its folder cannot be read"),
            (Some(w(true, false)), folder(), "git would prune it"),
            (Some(w(false, true)), Entry::Missing, "keeps it (locked)"),
            (
                Some(w(false, true)),
                folder(),
                "keeps it (locked), and the folder",
            ),
            (Some(w(false, false)), folder(), "is not its checkout"),
            (Some(w(false, false)), Entry::NoFolder, "a link"),
        ] {
            match listed(record.as_ref(), &entry, false) {
                Origin::Unknown(said) => assert!(said.contains(why), "{said}"),
                other => panic!("{record:?}: {other:?}"),
            }
        }
        assert_eq!(outside_git(&folder()), Origin::Here);
        assert_eq!(outside_git(&Entry::Missing), Origin::Gone);
        assert!(matches!(outside_git(&closed()), Origin::Unknown(_)));
        assert!(matches!(outside_git(&Entry::NoFolder), Origin::Unknown(_)));
    }

    /// #421, from its review: a folder is a worktree's checkout only when
    /// what git reads in it leads to the repository's record of that
    /// worktree, and back: not a folder made again where it was, not one
    /// with a `.git` pointing at the repository (which gives any folder
    /// its toplevel and common dir), not a copy of another worktree's
    /// `.git`, nor a link or a hard link to it.
    #[test]
    fn a_folder_is_a_worktree_only_as_its_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("repo");
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(
            &main,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "start",
            ],
        );
        let feat = dir.path().join("feat");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat",
                feat.to_str().unwrap(),
            ],
        );
        let common = git::common_dir(&main).unwrap();
        assert!(checked_out(&held(&main), &common, true));
        assert!(checked_out(&held(&feat), &common, false));
        // Each record its own: the main one is no linked worktree's.
        assert!(!checked_out(&held(&main), &common, false));
        assert!(!checked_out(&held(&feat), &common, true));

        // A `.git` pointing at the repository.
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(
            other.join(".git"),
            format!("gitdir: {}\n", main.join(".git").display()),
        )
        .unwrap();
        assert!(!checked_out(&held(&other), &common, false));
        // A copy of feat's `.git`: its record points back at feat.
        std::fs::copy(feat.join(".git"), other.join(".git")).unwrap();
        assert!(!checked_out(&held(&other), &common, false));

        // Another worktree, registered, whose `.git` leads to feat's record
        // (#421, from its 5th review): a hard link to feat's `.git`, or a
        // symbolic link to it (on Windows where this machine makes one).
        // feat's record names back feat's `.git`, the file this one leads
        // to, but not this one.
        let bee = dir.path().join("bee");
        git(
            &main,
            &["worktree", "add", "-q", "-b", "bee", bee.to_str().unwrap()],
        );
        let (dotgit, own) = (bee.join(".git"), std::fs::read(bee.join(".git")).unwrap());
        assert!(checked_out(&held(&bee), &common, false));
        std::fs::remove_file(&dotgit).unwrap();
        std::fs::hard_link(feat.join(".git"), &dotgit).unwrap();
        assert!(!checked_out(&held(&bee), &common, false), "a hard link");
        std::fs::remove_file(&dotgit).unwrap();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(feat.join(".git"), &dotgit).map(|()| true);
        #[cfg(windows)]
        let linked = match std::os::windows::fs::symlink_file(feat.join(".git"), &dotgit) {
            Err(e) if e.raw_os_error() == Some(1314) => Ok(false),
            made => made.map(|()| true),
        };
        if linked.unwrap() {
            assert!(!checked_out(&held(&bee), &common, false), "a symbolic link");
            std::fs::remove_file(&dotgit).unwrap();
        }
        // On Unix a symbolic link to a FIFO: not opened, not waited on.
        #[cfg(unix)]
        {
            let fifo = dir.path().join("fifo");
            let out = command("mkfifo").arg(&fifo).output().unwrap();
            assert!(out.status.success(), "mkfifo: {out:?}");
            std::os::unix::fs::symlink(&fifo, &dotgit).unwrap();
            assert!(!checked_out(&held(&bee), &common, false), "a FIFO");
            std::fs::remove_file(&dotgit).unwrap();
        }
        std::fs::write(&dotgit, own).unwrap();
        assert!(checked_out(&held(&bee), &common, false));

        // A `.git` that is a link, which git follows (#421, from its 4th
        // review): to the repository's folder (on Windows a junction), or
        // on Unix, for a linked worktree, to its `.git` file kept
        // elsewhere.
        let sym = dir.path().join("sym");
        std::fs::create_dir(&sym).unwrap();
        git(&sym, &["init", "-q", "-b", "main"]);
        let store = dir.path().join("sym.git");
        std::fs::rename(sym.join(".git"), &store).unwrap();
        folder_link(&store, &sym.join(".git"));
        let sym_common = git::common_dir(&sym).unwrap();
        assert!(checked_out(&held(&sym), &sym_common, true));
        assert!(!checked_out(&held(&sym), &sym_common, false));
        assert!(!checked_out(&held(&sym), &common, true));
        #[cfg(unix)]
        {
            let gitfile = dir.path().join("feat.gitfile");
            std::fs::rename(feat.join(".git"), &gitfile).unwrap();
            std::os::unix::fs::symlink(&gitfile, feat.join(".git")).unwrap();
            git(&feat, &["status", "--short"]);
            assert!(checked_out(&held(&feat), &common, false));
            assert!(!checked_out(&held(&feat), &common, true));
        }

        // feat's folder made again, with no checkout.
        std::fs::remove_dir_all(&feat).unwrap();
        std::fs::create_dir(&feat).unwrap();
        assert!(!checked_out(&held(&feat), &common, false));
    }

    /// #421, from its review: two folders are the same as the file system
    /// says, by which one each name leads to: on a volume that tells case
    /// apart, `repo` and `Repo` are two; on one that does not, one. Names
    /// that lead nowhere compare as names.
    #[test]
    fn the_same_folder_is_what_the_file_system_says() {
        let dir = tempfile::tempdir().unwrap();
        let lower = dir.path().join("repo");
        let upper = dir.path().join("Repo");
        std::fs::create_dir(&lower).unwrap();
        let two = std::fs::create_dir(&upper).is_ok();
        assert_eq!(same_dir(&lower, &upper), !two);
        assert!(same_dir(&lower, &lower.join("..").join("repo")));
        assert!(!same_dir(&lower, &dir.path().join("gone")));
        assert!(same_dir(
            &dir.path().join("gone").join("feat"),
            &dir.path().join("gone").join("feat")
        ));
        assert!(!same_dir(
            &dir.path().join("gone").join("feat"),
            &dir.path().join("gone").join("main")
        ));
    }
}

use super::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use super::inventory::is_symlink;
use super::origin::Root;
use super::put_back::{Back, NotBack, write_back};
#[cfg(windows)]
use crate::process::command;
use crate::text::sha256_hex;
use crate::{Actor, git};

/// What a test runs at a step of [`write_back`] or of the archive, by
/// the step's name.
type Hooks = HashMap<&'static str, Box<dyn FnOnce()>>;

thread_local! {
    /// What a test runs at a step ([`meanwhile`]).
    pub(super) static MEANWHILE: RefCell<Hooks> = RefCell::new(HashMap::new());
}

fn at_step(step: &'static str, hook: impl FnOnce() + 'static) {
    MEANWHILE.with(|m| m.borrow_mut().insert(step, Box::new(hook)));
}

pub(super) fn git(dir: &Path, args: &[&str]) {
    let out = git::git().args(args).current_dir(dir).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A link at `link` to the folder `target`: a symbolic link, or on
/// Windows a junction, which needs no privilege (`mklink /J`).
pub(super) fn folder_link(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let out = command("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "mklink /J: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert!(is_symlink(link), "{} is a link", link.display());
}

/// Takes away the link [`folder_link`] made, not what it points to.
fn unlink(link: &Path) {
    #[cfg(windows)]
    std::fs::remove_dir(link).unwrap();
    #[cfg(not(windows))]
    std::fs::remove_file(link).unwrap();
}

/// The folder at `dir`, held, as [`home`] gives it.
pub(super) fn held(dir: &Path) -> Root {
    Root::open(dir).unwrap()
}

fn empty(dir: &Path) -> bool {
    dir.read_dir().unwrap().next().is_none()
}

/// The file a put back made in `dir` under a fresh name, before it got
/// its own ([`folder::Folder::create`]).
fn fresh_in(dir: &Path) -> PathBuf {
    dir.read_dir()
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(".nomd-put-back-"))
        })
        .expect("the file made under a fresh name")
}

/// `docs` in `root` made a link to `to`, the folder kept aside.
#[cfg(unix)]
fn swap(root: &Path, to: &Path) {
    std::fs::rename(root.join("docs"), root.join("docs-kept")).unwrap();
    folder_link(to, &root.join("docs"));
}

/// `docs` in `root` the folder again ([`swap`]).
#[cfg(unix)]
fn swap_back(root: &Path) {
    unlink(&root.join("docs"));
    std::fs::rename(root.join("docs-kept"), root.join("docs")).unwrap();
}

/// #421, from its reviews: while a file goes back, another process may
/// give it another name (a hard link) elsewhere, or, on Unix, move a
/// folder on its way out of the worktree or make it a link, before
/// anything is written in it, while it is written, or once it has its
/// name. The file goes in by the folders held open ([`Way`]), never by
/// a path again, and is checked after each step: it is emptied and
/// taken back, by the folder held, wherever that went, the put back is
/// refused, and the row stays as it was; the copy is left nowhere out
/// of place, and another name given to it holds an empty file. On
/// Windows the folders and the file cannot move, nor the file be read,
/// while the put back holds them. Left alone, it goes back.
#[test]
fn a_folder_moved_or_made_a_link_while_the_file_goes_back_leaves_nothing_out_of_place() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join("docs")).unwrap();
    git(&root, &["init", "-q"]);
    std::fs::write(root.join("docs").join("notas.md"), "# Notas\n").unwrap();
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive_dir = root.join(".git").join("nomd").join("archive");
    let found = scan(&s, &root, &[]).unwrap();
    let id = archive(&mut s, &root, &archive_dir, &found).unwrap()[0]
        .row
        .id;
    // Beside the worktree, on its file system: a folder moved there
    // carries what is in it.
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    let docs = root.join("docs");

    let refused = |s: &mut Store, why: &str, done: &str| {
        let err = s
            .md_restore(&root, &archive_dir, id, None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(why) && err.contains(done) && err.contains("still archived"),
            "{err}"
        );
        assert_eq!(s.md_file(id).unwrap().status, MdStatus::Pending);
        assert!(!docs.join("notas.md").exists());
    };

    // Another name given to the file before anything is written in it:
    // emptied, and nothing was written.
    let early = outside.join("early.md");
    let (d, e) = (docs.clone(), early.clone());
    at_step("made", move || {
        std::fs::hard_link(fresh_in(&d), &e).unwrap();
    });
    refused(
        &mut s,
        "another name (a hard link) was given to the file made for it",
        "nothing was written in the file made for it; another name (a hard link)",
    );
    assert_eq!(std::fs::read(&early).unwrap(), b"");
    std::fs::remove_file(&early).unwrap();

    // The same once it has its own: emptied.
    let linked = outside.join("linked.md");
    let (d, l) = (docs.clone(), linked.clone());
    at_step("named", move || {
        std::fs::hard_link(d.join("notas.md"), &l).unwrap();
    });
    refused(
        &mut s,
        "another name (a hard link) was given to the file made for it",
        "is left, emptied",
    );
    assert_eq!(std::fs::read(&linked).unwrap(), b"");
    std::fs::remove_file(&linked).unwrap();
    assert!(empty(&docs) && empty(&outside));

    #[cfg(unix)]
    {
        // Made a link after it was looked at: the file is made in the
        // folder held, now aside, and taken back from there.
        let (r, to) = (root.clone(), outside.clone());
        at_step("walked", move || swap(&r, &to));
        refused(
            &mut s,
            "a folder on its way changed while it was put back",
            "nothing was written in the file made for it, which is taken back",
        );
        assert!(empty(&outside) && empty(&root.join("docs-kept")));
        swap_back(&root);

        // Moved out of the worktree while the copy is written: taken
        // back from where it went.
        let moved = dir.path().join("moved");
        let (d, m) = (docs.clone(), moved.clone());
        at_step("written", move || std::fs::rename(&d, &m).unwrap());
        refused(
            &mut s,
            "a folder on its way changed while it was put back",
            "the file made for it is emptied and taken back",
        );
        assert!(empty(&moved));
        std::fs::rename(&moved, &docs).unwrap();
    }

    // On Windows, held: the folder does not move, and nobody opens the
    // file, to read it or move it, before or after it has its name.
    #[cfg(windows)]
    {
        let d = docs.clone();
        at_step("walked", move || {
            assert!(std::fs::rename(&d, d.with_file_name("docs-kept")).is_err());
        });
        let d = docs.clone();
        at_step("made", move || {
            let fresh = fresh_in(&d);
            assert!(std::fs::read(&fresh).is_err());
            assert!(std::fs::rename(&fresh, d.join("other.md")).is_err());
        });
        let d = docs.clone();
        at_step("written", move || {
            assert!(std::fs::rename(&d, d.with_file_name("docs-kept")).is_err());
        });
        let d = docs.clone();
        at_step("named", move || {
            assert!(std::fs::read(d.join("notas.md")).is_err());
            assert!(std::fs::rename(&d, d.with_file_name("docs-kept")).is_err());
        });
    }

    // Left alone (on Windows, as it was held), it goes back.
    assert_eq!(
        s.md_restore(&root, &archive_dir, id, None).unwrap(),
        "docs/notas.md"
    );
    assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
    assert_eq!(
        std::fs::read_to_string(docs.join("notas.md")).unwrap(),
        "# Notas\n"
    );
    assert_eq!(s.md_file(id).unwrap().status, MdStatus::Restored);
    assert!(empty(&outside));
    let names: Vec<_> = docs
        .read_dir()
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["notas.md"], "no file left under a fresh name");
}

/// `path` with `-kept` after its name: where [`aside`] keeps it.
fn kept(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap().to_os_string();
    name.push("-kept");
    path.with_file_name(name)
}

/// The folder at `path` moved aside ([`kept`]), and a link to `to` put
/// where it was.
#[cfg(unix)]
fn aside(path: &Path, to: &Path) {
    std::fs::rename(path, kept(path)).unwrap();
    folder_link(to, path);
}

/// The folder [`aside`] moved back in its place.
#[cfg(unix)]
fn back(path: &Path) {
    unlink(path);
    std::fs::rename(kept(path), path).unwrap();
}

/// The files under `dir`, at any depth, but `.git`; links not followed.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for e in dir.read_dir().unwrap() {
        let e = e.unwrap();
        if e.file_name() == ".git" {
            continue;
        }
        if e.file_type().unwrap().is_dir() {
            files.extend(files_under(&e.path()));
        } else {
            files.push(e.path());
        }
    }
    files
}

/// #421, from its 4th review: the worktree's folder a file goes into is
/// held from the moment it is taken for that worktree ([`home`]), read
/// by the folder held while git's record of it is checked, and written
/// in, never opened by its path again; before the copy goes in, after
/// the last byte, and once the file has its name, its path must still
/// lead to it, for a file at its root too. On Unix, where it can move:
/// moved away, or made a link to another tree, or a folder above it
/// made one, at any of those steps, and the put back is refused, what
/// was made is taken back from the folder held, wherever it went,
/// nothing is written in the other tree, and the row stays as it was;
/// between being held and being checked, whether it is still the
/// worktree cannot be told. The same for the worktree asking, when the
/// file goes there. On Windows, held, neither it nor a folder above it
/// moves. Left alone, the files go back.
#[test]
fn the_worktree_moved_or_made_a_link_while_a_file_goes_back_leaves_nothing_out_of_place() {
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
    let trees = dir.path().join("trees");
    let feat = trees.join("feat");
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
    std::fs::write(feat.join("notes.md"), "# Notes\n").unwrap();
    std::fs::create_dir(feat.join("docs")).unwrap();
    std::fs::write(feat.join("docs").join("notas.md"), "# Notas\n").unwrap();
    std::fs::write(main.join("top.md"), "# Top\n").unwrap();
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    // Out of the worktrees, which move here.
    let archive_dir = dir.path().join("archive");
    let mut rows = Vec::new();
    for w in [&feat, &main] {
        let found = scan(&s, w, &[]).unwrap();
        rows.extend(archive(&mut s, w, &archive_dir, &found).unwrap());
    }
    let id = |p: &str| rows.iter().find(|a| a.row.path == p).unwrap().row.id;
    let (notes, notas, top) = (id("notes.md"), id("docs/notas.md"), id("top.md"));
    // Other trees, with the same folders, where a link would lead.
    let other = dir.path().join("other");
    std::fs::create_dir_all(other.join("docs")).unwrap();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("feat").join("docs")).unwrap();

    #[cfg(unix)]
    {
        let refused = |s: &mut Store, row: i64, why: &str, done: &str| {
            let err = s
                .md_restore(&main, &archive_dir, row, None)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(why) && err.contains(done) && err.contains("still archived"),
                "{err}"
            );
            assert_eq!(s.md_file(row).unwrap().status, MdStatus::Pending);
            assert!(files_under(&other).is_empty() && files_under(&elsewhere).is_empty());
        };
        let moved = format!(
            "the worktree's folder at {} was moved, or something else put at its path, while \
             it was put back",
            feat.display()
        );

        // Made a link to another tree once taken for the worktree,
        // before anything is made in it: the file is made in the folder
        // held, now aside, and taken back from there.
        let (f, o) = (feat.clone(), other.clone());
        at_step("home", move || aside(&f, &o));
        refused(
            &mut s,
            notes,
            &moved,
            "nothing was written in the file made for it, which is taken back",
        );
        assert!(files_under(&kept(&feat)).is_empty());
        back(&feat);

        // A folder above it made a link to a tree with the same names.
        let (t, e) = (trees.clone(), elsewhere.clone());
        at_step("home", move || aside(&t, &e));
        refused(
            &mut s,
            notas,
            &moved,
            "nothing was written in the file made for it, which is taken back",
        );
        assert!(files_under(&kept(&trees)).is_empty());
        back(&trees);

        // Made a link once held, before git's record of it is read:
        // what is read is the folder held, no longer at its path.
        let (f, o) = (feat.clone(), other.clone());
        at_step("held", move || aside(&f, &o));
        refused(
            &mut s,
            notes,
            "cannot tell whether",
            "its folder was moved, or something else put at its path, while it was \
             looked at",
        );
        assert!(files_under(&kept(&feat)).is_empty());
        assert!(files_under(&main).is_empty());
        back(&feat);

        // Moved away while the copy is written, a file at its root:
        // emptied, and taken back from where it went.
        let gone = dir.path().join("gone");
        let (f, g) = (feat.clone(), gone.clone());
        at_step("written", move || std::fs::rename(&f, &g).unwrap());
        refused(
            &mut s,
            notes,
            &moved,
            "the file made for it is emptied and taken back",
        );
        assert!(files_under(&gone).is_empty());
        std::fs::rename(&gone, &feat).unwrap();

        // Moved away once the file has its name.
        let (f, g) = (feat.clone(), gone.clone());
        at_step("named", move || std::fs::rename(&f, &g).unwrap());
        refused(
            &mut s,
            notas,
            &moved,
            "the file made for it is emptied and taken back",
        );
        assert!(files_under(&gone).is_empty());
        std::fs::rename(&gone, &feat).unwrap();

        // The worktree asking, where its own file goes, made a link.
        let (m, o) = (main.clone(), other.clone());
        at_step("home", move || aside(&m, &o));
        refused(
            &mut s,
            top,
            &format!("the worktree's folder at {} was moved", main.display()),
            "nothing was written in the file made for it, which is taken back",
        );
        assert!(files_under(&kept(&main)).is_empty());
        back(&main);
    }

    // Left alone, they go back. On Windows, held: neither the worktree's
    // folder nor one above it moves, from the moment it is taken for
    // the worktree on.
    #[cfg(windows)]
    let unmoved = |dirs: &[&PathBuf]| {
        let dirs: Vec<PathBuf> = dirs.iter().map(|d| d.to_path_buf()).collect();
        move || {
            for d in &dirs {
                assert!(
                    std::fs::rename(d, kept(d)).is_err(),
                    "{} moved",
                    d.display()
                );
            }
        }
    };
    #[cfg(windows)]
    for step in ["held", "home", "walked", "made", "written", "named"] {
        at_step(step, unmoved(&[&feat, &trees]));
    }
    assert_eq!(
        s.md_restore(&main, &archive_dir, notes, None).unwrap(),
        format!("notes.md in {}, where it was archived from", feat.display())
    );
    #[cfg(windows)]
    for step in ["home", "named"] {
        at_step(step, unmoved(&[&main]));
    }
    assert_eq!(
        s.md_restore(&main, &archive_dir, top, None).unwrap(),
        "top.md"
    );
    assert_eq!(
        s.md_restore(&main, &archive_dir, notas, None).unwrap(),
        format!(
            "docs/notas.md in {}, where it was archived from",
            feat.display()
        )
    );
    assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
    assert_eq!(
        std::fs::read_to_string(feat.join("notes.md")).unwrap(),
        "# Notes\n"
    );
    assert_eq!(
        std::fs::read_to_string(feat.join("docs").join("notas.md")).unwrap(),
        "# Notas\n"
    );
    assert_eq!(
        std::fs::read_to_string(main.join("top.md")).unwrap(),
        "# Top\n"
    );
    assert_eq!(
        files_under(&feat).len(),
        2,
        "no file left under a fresh name"
    );
    assert!(files_under(&other).is_empty() && files_under(&elsewhere).is_empty());
}

/// #421, from its reviews: a put back taken back takes only what it
/// made, by what it is, not by its name: the file (emptied first) and
/// the folders made for it, a folder only while empty. On Unix, where
/// another process can move them meanwhile, another file in the place
/// of the one made stays, and the one made, moved away, is left
/// emptied, and that is said; a folder made again in the place of one
/// made stays. On Windows they cannot move while held. The archived
/// copy at the path already, a file of its own, is found; anything else
/// there, a hard link to the copy in the archive included, is not
/// overwritten.
#[test]
fn taking_a_put_back_back_leaves_what_it_did_not_make() {
    let dir = tempfile::tempdir().unwrap();
    let into = dir.path().join("w");
    std::fs::create_dir(&into).unwrap();
    let copy = dir.path().join("copy.md");
    std::fs::write(&copy, "# Notas\n").unwrap();
    let sha = sha256_hex(b"# Notas\n");
    let put = || match write_back(held(&into), "a/b/n.md", &copy, &sha) {
        Ok(Back::Written(w)) => w,
        Err(NotBack::Cannot(why)) => panic!("not written: {why}"),
        _ => panic!("not written"),
    };
    let file = into.join("a").join("b").join("n.md");

    // Taken back whole.
    let w = put();
    assert_eq!(w.way.folders.iter().filter(|f| f.made).count(), 2);
    assert!(file.is_file());
    assert_eq!(w.undo(), "");
    assert!(!into.join("a").exists());

    #[cfg(unix)]
    {
        // Another file where the one made was: it stays, and the one
        // made, moved away, is emptied.
        let w = put();
        let moved = dir.path().join("moved.md");
        std::fs::rename(&file, &moved).unwrap();
        std::fs::write(&file, "# Another\n").unwrap();
        let left = w.undo();
        assert!(
            left.starts_with("; the file made at ")
                && left.contains("was moved away meanwhile, and is left where it went, emptied")
                && left.ends_with("the one there now is left as it is"),
            "{left}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Another\n");
        assert_eq!(std::fs::read(&moved).unwrap(), b"");
        std::fs::remove_dir_all(into.join("a")).unwrap();

        // A folder made again in the place of one made, which was
        // deleted: the new one stays, and nothing is said of the old.
        let w = put();
        std::fs::rename(&file, dir.path().join("moved-too.md")).unwrap();
        std::fs::create_dir(into.join("a").join("c")).unwrap();
        std::fs::remove_dir(into.join("a").join("b")).unwrap();
        std::fs::rename(into.join("a").join("c"), into.join("a").join("b")).unwrap();
        let left = w.undo();
        assert!(
            left.contains("moved-too") || left.contains("moved away"),
            "{left}"
        );
        assert!(into.join("a").join("b").is_dir());
        std::fs::remove_dir_all(into.join("a")).unwrap();
    }

    #[cfg(windows)]
    {
        // Held: neither the file nor a folder made moves.
        let w = put();
        assert!(std::fs::rename(&file, dir.path().join("moved.md")).is_err());
        assert!(std::fs::rename(into.join("a").join("b"), into.join("a").join("c")).is_err());
        assert!(std::fs::remove_dir_all(into.join("a")).is_err());
        assert_eq!(w.undo(), "");
        assert!(!into.join("a").exists());
    }

    // The archived copy there already, a file of its own: found, and
    // nothing written; anything else there: not overwritten.
    std::fs::create_dir_all(into.join("a").join("b")).unwrap();
    std::fs::write(&file, "# Notas\n").unwrap();
    assert!(matches!(
        write_back(held(&into), "a/b/n.md", &copy, &sha),
        Ok(Back::Found)
    ));
    std::fs::write(&file, "# Notas, half").unwrap();
    assert!(matches!(
        write_back(held(&into), "a/b/n.md", &copy, &sha),
        Err(NotBack::There)
    ));
    // A hard link to the copy in the archive: every edit would change
    // the archive too.
    std::fs::remove_file(&file).unwrap();
    std::fs::hard_link(&copy, &file).unwrap();
    assert!(matches!(
        write_back(held(&into), "a/b/n.md", &copy, &sha),
        Err(NotBack::There)
    ));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# Notas\n");
}

/// #421, from its review: two put backs at once. They reach one file
/// now from any worktree: the same row asked from two, or two rows of
/// one path. The status is read again under the database's lock and
/// the file is created new: the one that goes second is refused, and
/// what the first wrote stays. Here the first holds the lock while the
/// second, already past its first look at the row, waits for it: told
/// by the busy handler of its connection, which SQLite calls only once
/// it asks for the lock, not by a time to wait.
#[test]
fn two_put_backs_at_once_never_write_over_each_other() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    std::fs::create_dir_all(&main).unwrap();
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
    let db = dir.path().join("db").join("state.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let mut s = Store::open(&db, Actor::default()).unwrap();
    let archive_dir = s.md_archive_dir().unwrap();
    std::fs::write(main.join("same.md"), "# Same\n").unwrap();
    let mut rows = Vec::new();
    for text in ["# Notes, first\n", "# Notes, second\n"] {
        std::fs::write(main.join("notes.md"), text).unwrap();
        let found = scan(&s, &main, &[]).unwrap();
        rows.extend(archive(&mut s, &main, &archive_dir, &found).unwrap());
    }
    let id = |p: &str, text: &str| {
        let sha = sha256_hex(text.as_bytes());
        let of = rows.iter().find(|a| a.row.path == p && a.row.sha256 == sha);
        of.unwrap().row.id
    };
    let same = id("same.md", "# Same\n");
    let first = id("notes.md", "# Notes, first\n");
    let second = id("notes.md", "# Notes, second\n");
    drop(s);

    // `row` put back from feat, while another put back holds the lock
    // and does `other` (the same row, or another of the same path),
    // writing `text` at `path` in the repository.
    let race = |row: i64, other: i64, path: &str, text: &str| -> String {
        let holder = rusqlite::Connection::open(&db).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let mut s = Store::open(&db, Actor::default()).unwrap();
        let waits = Arc::new(AtomicBool::new(false));
        let told = Arc::clone(&waits);
        s.connection_mut()
            .busy_handler(Some(move |tries: i32| {
                told.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(5));
                tries < 2000
            }))
            .unwrap();
        let (feat, archive_dir) = (feat.clone(), archive_dir.clone());
        let asking = std::thread::spawn(move || {
            s.md_restore(&feat, &archive_dir, row, None)
                .map_err(|e| e.to_string())
        });
        // Past its first look at the row, waiting for the lock.
        let since = Instant::now();
        while !waits.load(Ordering::SeqCst) {
            if asking.is_finished() {
                panic!("it did not wait for the lock: {:?}", asking.join());
            }
            assert!(since.elapsed() < Duration::from_secs(60), "never waited");
            std::thread::sleep(Duration::from_millis(1));
        }
        holder
            .execute(
                "UPDATE md_files SET status = 'restored' WHERE id = ?1",
                [other],
            )
            .unwrap();
        std::fs::write(main.join(path), text).unwrap();
        holder.execute_batch("COMMIT").unwrap();
        asking.join().unwrap().unwrap_err()
    };

    let err = race(same, same, "same.md", "# Same, by the first\n");
    assert!(err.contains("was already put back"), "{err}");
    assert_eq!(
        std::fs::read_to_string(main.join("same.md")).unwrap(),
        "# Same, by the first\n"
    );
    assert!(!feat.join("same.md").exists());

    let err = race(first, second, "notes.md", "# Notes, second\n");
    assert!(
        err.contains("notes.md exists again in ") && err.contains("not overwritten"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(main.join("notes.md")).unwrap(),
        "# Notes, second\n"
    );
    let s = Store::open(&db, Actor::default()).unwrap();
    assert_eq!(s.md_file(first).unwrap().status, MdStatus::Pending);
}

/// A store on a database file in `dir`, and its archive.
fn store_in(dir: &Path) -> (PathBuf, Store, PathBuf) {
    let db = dir.join("db").join("state.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let s = Store::open(&db, Actor::default()).unwrap();
    let archive_dir = s.md_archive_dir().unwrap();
    (db, s, archive_dir)
}

/// #474: the scan records a file, then takes it out of the worktree. A
/// put back of its row in between, by another process, finds the file
/// still there, as archived, and takes it as put back: the scan, which
/// takes the file out under the database's lock with the row read
/// again, leaves it where it is, put back. A put back that comes while
/// the scan holds that lock waits for it (told by the busy handler of
/// its connection, as in the race of two put backs), and then writes
/// the file again.
#[test]
fn a_file_put_back_while_it_is_archived_stays_put_back() {
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    let (db, mut s, archive_dir) = store_in(dir.path());

    // Between its row and taking it out.
    std::fs::write(root.join("notes.md"), "# Notes\n").unwrap();
    let found = scan(&s, &root, &[]).unwrap();
    let said = Rc::new(RefCell::new(String::new()));
    {
        let (db, root, archive_dir) = (db.clone(), root.clone(), archive_dir.clone());
        let said = Rc::clone(&said);
        at_step("recorded", move || {
            let mut other = Store::open(&db, Actor::default()).unwrap();
            let id = other.md_files(None).unwrap()[0].id;
            *said.borrow_mut() = other.md_restore(&root, &archive_dir, id, None).unwrap();
        });
    }
    let rows = archive(&mut s, &root, &archive_dir, &found).unwrap();
    assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
    assert_eq!(
        *said.borrow(),
        "notes.md (it was there already, as archived)"
    );
    assert_eq!(rows[0].row.status, MdStatus::Restored);
    assert_eq!(
        std::fs::read_to_string(root.join("notes.md")).unwrap(),
        "# Notes\n"
    );
    assert!(s.md_pending_line().unwrap().is_none());
    let again = scan(&s, &root, &[]).unwrap();
    assert!(matches!(&again[0].action, Action::Keep(why) if why.contains("put back")));

    // While the scan takes it out, holding the lock.
    std::fs::write(root.join("todo.md"), "# Todo\n").unwrap();
    let found = scan(&s, &root, &[]).unwrap();
    type Asking = std::thread::JoinHandle<std::result::Result<String, String>>;
    let asking: Rc<RefCell<Option<Asking>>> = Rc::new(RefCell::new(None));
    {
        let (db, root, archive_dir) = (db.clone(), root.clone(), archive_dir.clone());
        let asking = Rc::clone(&asking);
        at_step("taking", move || {
            let mut other = Store::open(&db, Actor::default()).unwrap();
            let id = other.md_files(Some(MdStatus::Pending)).unwrap()[0].id;
            let waits = Arc::new(AtomicBool::new(false));
            let told = Arc::clone(&waits);
            other
                .connection_mut()
                .busy_handler(Some(move |tries: i32| {
                    told.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(5));
                    tries < 2000
                }))
                .unwrap();
            let thread = std::thread::spawn(move || {
                other
                    .md_restore(&root, &archive_dir, id, None)
                    .map_err(|e| e.to_string())
            });
            let since = Instant::now();
            while !waits.load(Ordering::SeqCst) {
                if thread.is_finished() {
                    panic!("it did not wait for the lock: {:?}", thread.join());
                }
                assert!(since.elapsed() < Duration::from_secs(60), "never waited");
                std::thread::sleep(Duration::from_millis(1));
            }
            *asking.borrow_mut() = Some(thread);
        });
    }
    let rows = archive(&mut s, &root, &archive_dir, &found).unwrap();
    let thread = asking.borrow_mut().take().expect("the hook ran");
    assert_eq!(thread.join().unwrap().unwrap(), "todo.md");
    assert_eq!(
        s.md_file(rows[0].row.id).unwrap().status,
        MdStatus::Restored
    );
    assert_eq!(
        std::fs::read_to_string(root.join("todo.md")).unwrap(),
        "# Todo\n"
    );
}

/// #643: the file leaves by the folders held, not by its path: with a
/// folder of the path made a link to one outside after the scan read
/// it, the file there with the same content stays, and so does the one
/// of the worktree, with nothing recorded. One saved over (a new file
/// renamed to its name) once the old was read and checked stays too;
/// on Windows nobody can save over it then, and the old one leaves.
#[test]
fn a_file_swapped_as_it_leaves_the_worktree_is_not_taken_away() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let docs = root.join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    git(&root, &["init", "-q"]);
    let (_, mut s, archive_dir) = store_in(dir.path());
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    for d in [&docs, &outside] {
        std::fs::write(d.join("notes.md"), "# Notes\n").unwrap();
    }
    let found = scan(&s, &root, &[]).unwrap();

    let kept = root.join("docs-kept");
    {
        let (docs, kept, outside) = (docs.clone(), kept.clone(), outside.clone());
        at_step("taking", move || {
            std::fs::rename(&docs, &kept).unwrap();
            folder_link(&outside, &docs);
        });
    }
    let err = archive(&mut s, &root, &archive_dir, &found)
        .unwrap_err()
        .to_string();
    assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
    assert!(err.contains("docs in its path is now a link"), "{err}");
    assert!(outside.join("notes.md").is_file(), "not the worktree's");
    assert!(kept.join("notes.md").is_file());
    assert!(s.md_files(None).unwrap().is_empty());
    unlink(&docs);
    std::fs::rename(&kept, &docs).unwrap();

    // Saved over between the check and the removal.
    let saved = std::rc::Rc::new(RefCell::new(false));
    {
        let (docs, saved) = (docs.clone(), std::rc::Rc::clone(&saved));
        at_step("checked", move || {
            let new = docs.join("notes.tmp");
            std::fs::write(&new, "# New\n").unwrap();
            *saved.borrow_mut() = std::fs::rename(&new, docs.join("notes.md")).is_ok();
        });
    }
    let archived = archive(&mut s, &root, &archive_dir, &found);
    assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
    assert_eq!(*saved.borrow(), cfg!(unix));
    if cfg!(unix) {
        let err = archived.unwrap_err().to_string();
        assert!(err.contains("it changed while it was archived"), "{err}");
        assert_eq!(
            std::fs::read_to_string(docs.join("notes.md")).unwrap(),
            "# New\n"
        );
        assert!(s.md_files(None).unwrap().is_empty());
    } else {
        assert_eq!(archived.unwrap().len(), 1);
        assert!(!docs.join("notes.md").exists());
    }
}

/// #732: `md_done` reads the row and writes it in one transaction. A put
/// back of the file by another process, come between the two, waits for
/// it (told by the busy handler of its connection), and then puts back a
/// converted file: the row ends restored, with what the file became.
/// Before, the put back went first and the row then said converted, with
/// the file back in the worktree. One put back earlier is refused.
#[test]
fn a_file_put_back_while_it_is_closed_ends_put_back() {
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    let (db, mut s, archive_dir) = store_in(dir.path());
    std::fs::write(root.join("notes.md"), "# Notes\n").unwrap();
    let found = scan(&s, &root, &[]).unwrap();
    let id = archive(&mut s, &root, &archive_dir, &found).unwrap()[0]
        .row
        .id;

    type Asking = std::thread::JoinHandle<std::result::Result<String, String>>;
    let asking: Rc<RefCell<Option<Asking>>> = Rc::new(RefCell::new(None));
    {
        let (root, archive_dir) = (root.clone(), archive_dir.clone());
        let asking = Rc::clone(&asking);
        at_step("converting", move || {
            let mut other = Store::open(&db, Actor::default()).unwrap();
            let waits = Arc::new(AtomicBool::new(false));
            let told = Arc::clone(&waits);
            other
                .connection_mut()
                .busy_handler(Some(move |tries: i32| {
                    told.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(5));
                    tries < 2000
                }))
                .unwrap();
            let thread = std::thread::spawn(move || {
                other
                    .md_restore(&root, &archive_dir, id, None)
                    .map_err(|e| e.to_string())
            });
            let since = Instant::now();
            while !waits.load(Ordering::SeqCst) {
                if thread.is_finished() {
                    panic!("it did not wait for the lock: {:?}", thread.join());
                }
                assert!(since.elapsed() < Duration::from_secs(60), "never waited");
                std::thread::sleep(Duration::from_millis(1));
            }
            *asking.borrow_mut() = Some(thread);
        });
    }
    s.md_done(id, "into items", true).unwrap();
    let thread = asking.borrow_mut().take().expect("the hook ran");
    assert_eq!(thread.join().unwrap().unwrap(), "notes.md");
    let f = s.md_file(id).unwrap();
    assert_eq!(f.status, MdStatus::Restored);
    assert_eq!(f.note.as_deref(), Some("into items"));
    assert_eq!(
        std::fs::read_to_string(root.join("notes.md")).unwrap(),
        "# Notes\n"
    );

    let err = s.md_done(id, "again", true).unwrap_err().to_string();
    assert!(err.contains("is already restored"), "{err}");
    assert_eq!(s.md_file(id).unwrap().status, MdStatus::Restored);
}

/// #474: two scans of one worktree record the same file before either
/// takes it out, the second's row a duplicate of the first's, and one
/// of the two rows is put back in between: the put back finds the file
/// still there, as archived, and takes it as put back. Neither scan
/// takes it out then, the one whose own row still says archived
/// included: a file put back at its path with its content stays,
/// whichever row was put back. That other row stays archived with its
/// copy, to convert as it says: the first copy put back unread hands
/// the conversion to the second (`hand_over`); with the second put
/// back, the first is still the copy to convert.
#[test]
fn a_file_put_back_by_either_of_two_rows_of_its_path_stays_put_back() {
    use std::rc::Rc;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    let (db, mut s, archive_dir) = store_in(dir.path());
    // Which row is put back: the first scan's (0), or the second's (1).
    for (back, text) in [(0, "# Notes\n"), (1, "# Notes, again\n")] {
        std::fs::write(root.join("notes.md"), text).unwrap();
        let found = scan(&s, &root, &[]).unwrap();
        assert_eq!(found[0].action, Action::Archive);
        let theirs: Rc<RefCell<Vec<Archived>>> = Rc::default();
        let said: Rc<RefCell<String>> = Rc::default();
        {
            let (db, root, archive_dir) = (db.clone(), root.clone(), archive_dir.clone());
            let (theirs, said) = (Rc::clone(&theirs), Rc::clone(&said));
            let sha = found[0].sha256.clone();
            // The first scan's row recorded: the second scan records the
            // file too, and before it takes it out, a row is put back.
            at_step("recorded", move || {
                let mut other = Store::open(&db, Actor::default()).unwrap();
                let found = scan(&other, &root, &[]).unwrap();
                assert!(matches!(found[0].action, Action::Duplicate(_)));
                {
                    let (db, root, archive_dir) = (db.clone(), root.clone(), archive_dir.clone());
                    at_step("recorded", move || {
                        let mut third = Store::open(&db, Actor::default()).unwrap();
                        let rows: Vec<i64> = third
                            .md_files(None)
                            .unwrap()
                            .into_iter()
                            .filter(|r| r.sha256 == sha)
                            .map(|r| r.id)
                            .collect();
                        assert_eq!(rows.len(), 2);
                        *said.borrow_mut() = third
                            .md_restore(&root, &archive_dir, rows[back], None)
                            .unwrap();
                    });
                }
                *theirs.borrow_mut() = archive(&mut other, &root, &archive_dir, &found).unwrap();
            });
        }
        let ours = archive(&mut s, &root, &archive_dir, &found).unwrap();
        assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
        let theirs = theirs.borrow();
        let (first, second) = (&ours[0].row, &theirs[0].row);
        let (put, kept) = if back == 0 {
            (first.id, second.id)
        } else {
            (second.id, first.id)
        };
        assert_eq!(
            std::fs::read_to_string(root.join("notes.md"))
                .ok()
                .as_deref(),
            Some(text),
            "taken out of the worktree, though md #{put} was put back"
        );
        assert_eq!((ours[0].left, theirs[0].left), (Some(put), Some(put)));
        assert_eq!(second.duplicate_of.is_some(), back == 1);
        let heir = if back == 0 {
            format!("; md #{kept} notes.md, archived as its duplicate, is now the copy to convert")
        } else {
            String::new()
        };
        assert_eq!(
            *said.borrow(),
            format!("notes.md (it was there already, as archived){heir}")
        );
        for (row, id) in [(first, first.id), (second, second.id)] {
            let status = if id == put {
                MdStatus::Restored
            } else {
                MdStatus::Pending
            };
            assert_eq!(row.status, status, "md #{id}");
            assert_eq!(s.md_file(id).unwrap().status, status, "md #{id}");
        }
        s.md_classify(kept, "other", "notes").unwrap();
        assert!(
            s.md_part(&archive_dir, kept, 1)
                .unwrap()
                .contains(text.trim_end())
        );
        let again = scan(&s, &root, &[]).unwrap();
        assert_eq!(
            again[0].action,
            Action::Keep(format!("put back before (md #{put})"))
        );
    }
    let check = s.md_archive_check(&archive_dir).unwrap();
    assert!(
        check.missing.is_empty() && check.changed.is_empty() && check.unrecorded.is_empty(),
        "{check:?}"
    );
}

/// #474: each copy goes into a folder of its own in the archive. Two
/// worktrees with a file of the same path and content, archived at
/// once: the second scan writes, records and takes out its own while
/// the first is between its copy and its row; then the first one's file
/// changes, so it deletes its row and takes its copy back. The second's
/// copy stays: a shared one would be gone, and its row with it.
#[test]
fn two_scans_of_one_path_and_content_never_share_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (dir.path().join("one"), dir.path().join("two"));
    for r in [&one, &two] {
        std::fs::create_dir_all(r).unwrap();
        git(r, &["init", "-q"]);
        std::fs::write(r.join("notes.md"), "# Notes\n").unwrap();
    }
    let (db, mut s, archive_dir) = store_in(dir.path());
    let found = scan(&s, &one, &[]).unwrap();
    {
        let (db, one, two, archive_dir) =
            (db.clone(), one.clone(), two.clone(), archive_dir.clone());
        at_step("copied", move || {
            let mut other = Store::open(&db, Actor::default()).unwrap();
            let found = scan(&other, &two, &[]).unwrap();
            let rows = archive(&mut other, &two, &archive_dir, &found).unwrap();
            assert_eq!(rows[0].row.status, MdStatus::Pending);
            std::fs::write(one.join("notes.md"), "# Notes, edited\n").unwrap();
        });
    }
    let err = archive(&mut s, &one, &archive_dir, &found)
        .unwrap_err()
        .to_string();
    assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
    assert!(
        err.contains("notes.md: it changed while it was archived; left in place"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(one.join("notes.md")).unwrap(),
        "# Notes, edited\n"
    );
    assert!(!two.join("notes.md").exists());
    let rows = s.md_files(None).unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.worktree.as_deref(), Some(&*two.to_string_lossy()));
    s.md_classify(row.id, "other", "notes").unwrap();
    assert!(
        s.md_part(&archive_dir, row.id, 1)
            .unwrap()
            .contains("# Notes")
    );
    let check = s.md_archive_check(&archive_dir).unwrap();
    assert!(
        check.missing.is_empty() && check.changed.is_empty() && check.unrecorded.is_empty(),
        "{check:?}"
    );
    s.md_restore(&two, &archive_dir, row.id, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(two.join("notes.md")).unwrap(),
        "# Notes\n"
    );
}

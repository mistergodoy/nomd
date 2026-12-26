//! The markdown files a project had before nomd: the scan that finds them,
//! their archive, the conversion that reads them in parts, and their way back
//! to the worktree.

mod common;

#[path = "mdarchive/conversion.rs"]
mod conversion;
#[path = "mdarchive/duplicates.rs"]
mod duplicates;
#[path = "mdarchive/inventory.rs"]
mod inventory;
#[path = "mdarchive/parts.rs"]
mod parts;
#[path = "mdarchive/put_back.rs"]
mod put_back;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{add_worktree, git, new_repo, open};
use nomd_core::encoding::decode;
use nomd_core::mdarchive::{
    self, Action, Found, MdCategory, MdFile, MdStatus, PART_CHARS, split_parts,
};
use nomd_core::text::sha256_hex;
use nomd_core::{Actor, Store};

/// A database in memory, and the folder where nomd archives the files of the
/// repository at `root`.
fn in_memory(root: &Path) -> (Store, PathBuf) {
    let s = Store::open_in_memory(Actor::default()).unwrap();
    (s, root.join(".git").join("nomd").join("archive"))
}

/// The files `found` in `root` archived: their rows.
fn archive_found(s: &mut Store, root: &Path, archive: &Path, found: &[Found]) -> Vec<MdFile> {
    let archived = mdarchive::archive(s, root, archive, found).unwrap();
    archived.into_iter().map(|a| a.row).collect()
}

/// Every file a scan of `root` finds, archived: their rows.
fn archive_all(s: &mut Store, root: &Path, archive: &Path) -> Vec<MdFile> {
    let found = mdarchive::scan(s, root, &[]).unwrap();
    archive_found(s, root, archive, &found)
}

/// The file at `path` among those a scan `found`.
fn file_at<'a>(found: &'a [Found], path: &str) -> &'a Found {
    found
        .iter()
        .find(|f| f.path == path)
        .unwrap_or_else(|| panic!("{path} not found"))
}

/// Why file `id` does not go back into `root`.
fn restore_refused(s: &mut Store, root: &Path, archive: &Path, id: i64) -> String {
    let refused = s.md_restore(root, archive, id, None).unwrap_err();
    refused.to_string()
}

/// A long document: sections with paragraphs of numbered sentences, a
/// list, a code block with blank lines inside.
fn document() -> String {
    let mut doc = String::from("# Project notes\n\nIntro sentence one. Intro sentence two.\n\n");
    let mut n = 0;
    for section in 1..=6 {
        doc.push_str(&format!("## Section {section}\n\n"));
        for _ in 0..4 {
            let mut para = String::new();
            for _ in 0..12 {
                n += 1;
                para.push_str(&format!(
                    "Sentence {n} says something about the parser and the queue. "
                ));
            }
            doc.push_str(para.trim_end());
            doc.push_str("\n\n");
        }
        doc.push_str("- first item of the list\n- second item of the list\n\n");
        doc.push_str("```rust\nfn main() {\n\n    println!(\"hi\");\n}\n```\n\n");
    }
    doc
}

fn write(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// Classifies every pending file as `other`, so that their parts can be
/// read (#705).
fn classify_all(s: &mut Store) {
    for f in s.md_files(Some(MdStatus::Pending)).unwrap() {
        s.md_classify(f.id, "other", "a file").unwrap();
    }
}

/// A symbolic link at `link` to `target`, or `false` where this machine
/// cannot make one: Windows without the privilege (os error 1314, no
/// Developer Mode), where the test is skipped. Anywhere else a failure
/// fails the test.
fn symlink(target: &Path, link: &Path, dir: bool) -> bool {
    #[cfg(unix)]
    {
        let _ = dir;
        std::os::unix::fs::symlink(target, link)
            .unwrap_or_else(|e| panic!("symlink {}: {e}", link.display()));
        true
    }
    #[cfg(windows)]
    {
        let made = if dir {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        };
        match made {
            Ok(()) => true,
            Err(e) if e.raw_os_error() == Some(1314) => {
                eprintln!("skipped: this Windows cannot make a symbolic link ({e})");
                false
            }
            Err(e) => panic!("symlink {}: {e}", link.display()),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link, dir);
        false
    }
}

/// Whether the temporary folder `dir` is in a git worktree, where what a
/// test asks of a folder outside git cannot be seen: said, and skipped.
fn skipped_in_git(dir: &Path) -> bool {
    let inside = nomd_core::git::info(dir).is_some();
    if inside {
        eprintln!("skipped: the temporary folder is inside a git worktree");
    }
    inside
}

/// The copies of `path` (content `text`) in `archive`: each in a folder of
/// its own under the first 12 of its SHA-256 (#474).
fn copies_of(archive: &Path, path: &str, text: &str) -> Vec<std::path::PathBuf> {
    let top = archive.join(&sha256_hex(text.as_bytes())[..12]);
    let Ok(own) = top.read_dir() else {
        return Vec::new();
    };
    own.map(|d| d.unwrap().path().join(path))
        .filter(|p| p.symlink_metadata().is_ok())
        .collect()
}

/// The one copy of `path` (content `text`) in `archive`.
fn copy_of(archive: &Path, path: &str, text: &str) -> std::path::PathBuf {
    let mut all = copies_of(archive, path, text);
    assert_eq!(all.len(), 1, "{all:?}");
    all.pop().unwrap()
}

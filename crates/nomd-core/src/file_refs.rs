//! How an item names a file: by its path from the root of the worktree, with
//! forward slashes, as git names it, however the command line, an agent or an
//! import gave it (#352, #562).

use std::path::{Component, Path};

use crate::location::lexical;
use crate::model::{ItemPatch, RefKind};
use crate::{Result, Store, secrets};

/// `path` with forward slashes, as git names a file and the database keeps it.
pub(crate) fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// `path`, as the disk or git gave it, with forward slashes. Unlike
/// [`slashed`], a `\` stays outside Windows, where it is a character of the
/// name: `a\b.md` is not the file `b.md` of a folder `a` (#851).
pub(crate) fn slashed_from_disk(path: &Path) -> String {
    if cfg!(windows) {
        slashed(path)
    } else {
        path.to_string_lossy().into_owned()
    }
}

/// How `file` is recorded, a path as the command line gave it (relative to
/// `cwd`, or absolute): from `root`, the root of the worktree, with
/// forward slashes, as git names it (#352). For an import, it is the
/// reference of every item the file gives and the key that keeps its
/// handoff from coming in twice, so `docs/HANDOFF.md`,
/// `./docs/HANDOFF.md`, `HANDOFF.md` from inside `docs`, its absolute path
/// and, on Windows, `docs\HANDOFF.md` or the drive letter in the other case
/// all record one `docs/HANDOFF.md`.
///
/// Read through the file system: `..`, a short 8.3 name and a case
/// Windows ignores come out as the disk has them. A link keeps its own
/// name, not that of what it points to. A file outside `root` keeps its
/// absolute path.
pub fn source_path(root: &Path, cwd: &Path, file: &Path) -> String {
    let given = cwd.join(file);
    let canonical = |p: &Path| std::fs::canonicalize(p).ok();
    let resolved = if given.is_symlink() {
        given
            .parent()
            .and_then(canonical)
            .zip(given.file_name())
            .map(|(dir, name)| dir.join(name))
    } else {
        canonical(&given)
    };
    let lexical = lexical(&given);
    let inside = resolved
        .as_deref()
        .zip(canonical(root))
        .and_then(|(f, r)| f.strip_prefix(r).ok())
        .or_else(|| lexical.strip_prefix(root).ok());
    let path = inside.unwrap_or_else(|| resolved.as_deref().unwrap_or(&lexical));
    let text = slashed(path);
    // `canonicalize` gives `\\?\C:\...` on Windows: the drive is enough.
    match text.strip_prefix("//?/") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text,
    }
}

/// How a file reference given as `file` is recorded (#562): as
/// [`source_path`] gives it, from `root`. The contract is a path from the
/// root of the worktree, but one typed in a folder below it (`cwd`; `None`
/// where the caller has none, as over MCP) is that folder's when the file
/// is there, or when it starts with `./` or `../`. A file that is not on
/// disk (not written yet, or gone) is otherwise from the root. A URL, or
/// a text that comes to no path, stays as given.
pub fn file_ref(root: &Path, cwd: Option<&Path>, file: &str) -> String {
    let path = Path::new(file.trim());
    if path.as_os_str().is_empty() || file.contains("://") {
        return file.to_owned();
    }
    let dotted = matches!(
        path.components().next(),
        Some(Component::CurDir | Component::ParentDir)
    );
    let from = cwd
        .filter(|c| dotted || std::fs::symlink_metadata(c.join(path)).is_ok())
        .unwrap_or(root);
    match source_path(root, from, path) {
        p if p.is_empty() => file.to_owned(),
        p => p,
    }
}

impl Store {
    /// The files `patch` adds to item `id` and takes off it, as they are
    /// recorded ([`file_ref`]). One to take off that the item lists as
    /// given is that one: a reference from before #562, spelled some other
    /// way, still comes off. So does one with a secret, from before they
    /// were refused (#325), given masked, as `show` lists it: each the item
    /// has under that mask.
    pub fn place_files(
        &self,
        id: i64,
        patch: &mut ItemPatch,
        root: &Path,
        cwd: Option<&Path>,
    ) -> Result<()> {
        let is_file = |(kind, _): &(RefKind, String)| *kind == RefKind::File;
        if patch.remove_refs.iter().any(is_file) {
            let listed = self.show(id)?.refs;
            let mut remove = Vec::new();
            for mut r in std::mem::take(&mut patch.remove_refs) {
                if is_file(&r) && !listed.iter().any(|l| is_file(l) && l.1 == r.1.trim()) {
                    let masked = listed.iter().filter(|l| {
                        r.1.contains(secrets::MASK_PREFIX)
                            && is_file(l)
                            && secrets::mask(&l.1) == r.1.trim()
                    });
                    let before = remove.len();
                    remove.extend(masked.cloned());
                    if remove.len() > before {
                        continue;
                    }
                    r.1 = file_ref(root, cwd, &r.1);
                }
                remove.push(r);
            }
            patch.remove_refs = remove;
        }
        for r in patch.add_refs.iter_mut().filter(|r| is_file(r)) {
            r.1 = file_ref(root, cwd, &r.1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #352: one file, however the command names it and from wherever it
    /// runs, is recorded as one path from the root of the worktree.
    #[test]
    fn a_source_is_its_path_from_the_root_however_given() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let docs = root.join("docs");
        std::fs::create_dir(&docs).unwrap();
        let file = docs.join("HANDOFF.md");
        std::fs::write(&file, "Fiz o lexer.\n").unwrap();
        let absolute = file.to_string_lossy().into_owned();
        // As git prints the root: forward slashes, even on Windows.
        let git_root = root.to_string_lossy().replace('\\', "/");
        let mut given = vec![
            (root, "docs/HANDOFF.md".to_owned()),
            (root, "./docs/HANDOFF.md".to_owned()),
            (root, "docs/../docs/HANDOFF.md".to_owned()),
            (root, absolute.clone()),
            (docs.as_path(), "HANDOFF.md".to_owned()),
            (docs.as_path(), "./HANDOFF.md".to_owned()),
            (docs.as_path(), "../docs/HANDOFF.md".to_owned()),
            (docs.as_path(), absolute.clone()),
        ];
        if cfg!(windows) {
            let swapped: String = absolute
                .chars()
                .take(1)
                .map(|c| {
                    if c.is_ascii_uppercase() {
                        c.to_ascii_lowercase()
                    } else {
                        c.to_ascii_uppercase()
                    }
                })
                .chain(absolute.chars().skip(1))
                .collect();
            given.extend([
                (root, "docs\\HANDOFF.md".to_owned()),
                (root, ".\\docs\\HANDOFF.md".to_owned()),
                (root, "docs/handoff.md".to_owned()),
                (root, swapped.clone()),
                (root, absolute.replace('\\', "/")),
                (docs.as_path(), "..\\docs\\HANDOFF.md".to_owned()),
                (docs.as_path(), swapped),
            ]);
        }
        for (cwd, path) in &given {
            for r in [root, Path::new(&git_root)] {
                assert_eq!(
                    source_path(r, cwd, Path::new(path)),
                    "docs/HANDOFF.md",
                    "{path:?} from {cwd:?}, root {r:?}"
                );
            }
        }

        // Outside the root: its absolute path, with forward slashes.
        let other = tempfile::tempdir().unwrap();
        let elsewhere = other.path().join("notes.md");
        std::fs::write(&elsewhere, "x").unwrap();
        let s = source_path(root, &docs, &elsewhere);
        assert!(
            Path::new(&s).is_absolute()
                && Path::new(&s).is_file()
                && s.ends_with("/notes.md")
                && !s.contains('\\')
                && !s.starts_with("//?/"),
            "{s}"
        );
        assert_eq!(source_path(root, other.path(), Path::new("notes.md")), s);
    }

    /// #562: a file reference is a path from the root, typed from a folder
    /// below it or not, with the file on disk or not.
    #[test]
    fn a_file_reference_is_its_path_from_the_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("y.rs"), "").unwrap();
        std::fs::write(root.join("y.rs"), "").unwrap();
        std::fs::write(root.join("top.rs"), "").unwrap();
        let absolute = |name: &str| root.join(name).to_string_lossy().into_owned();
        let mut cases = vec![
            (None, "sub/y.rs".to_owned(), "sub/y.rs"),
            (None, " ./sub/y.rs ".to_owned(), "sub/y.rs"),
            (None, absolute("sub/y.rs"), "sub/y.rs"),
            (None, "./sub/new.rs".to_owned(), "sub/new.rs"),
            (None, absolute("sub/new.rs"), "sub/new.rs"),
            (Some(&sub), "y.rs".to_owned(), "sub/y.rs"),
            (Some(&sub), "../y.rs".to_owned(), "y.rs"),
            // Not in the folder: from the root, as the contract says.
            (Some(&sub), "top.rs".to_owned(), "top.rs"),
            (Some(&sub), "sub/y.rs".to_owned(), "sub/y.rs"),
            (Some(&sub), "sub/new.rs".to_owned(), "sub/new.rs"),
            (Some(&sub), "./new.rs".to_owned(), "sub/new.rs"),
            // No path: as given.
            (None, " ".to_owned(), " "),
            (None, ".".to_owned(), "."),
            (
                None,
                "https://a.example/b".to_owned(),
                "https://a.example/b",
            ),
        ];
        if cfg!(windows) {
            cases.push((None, ".\\sub\\y.rs".to_owned(), "sub/y.rs"));
            cases.push((None, "sub\\new.rs".to_owned(), "sub/new.rs"));
        }
        for (cwd, given, want) in &cases {
            assert_eq!(
                file_ref(root, cwd.map(|c| c.as_path()), given),
                *want,
                "{given:?} from {cwd:?}"
            );
        }
    }
}

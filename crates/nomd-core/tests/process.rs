//! #657: every process the workspace starts, its tests' included, comes
//! from `nomd_core::process::command`, which on Windows opens no console
//! window from a process that has no console. A `Command` made anywhere
//! else would open one again, on the owner's screen, each time it ran.

use std::path::{Path, PathBuf};

/// Every `.rs` under `dir`, at any depth.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The sources of every crate of the workspace (`crates/`), the code and
/// the tests, are read; std's `Command` is made only in `process.rs`,
/// once, and named nowhere by another name (`as`, or the type's path in
/// `<...>::`). The strings sought are split, so this file's do not count.
#[test]
fn every_process_comes_from_process_command() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let helper = crates.join("nomd-core").join("src").join("process.rs");
    let mut files = Vec::new();
    sources(crates, &mut files);
    for dir in [
        "nomd-core/src",
        "nomd-core/tests",
        "nomd/src",
        "nomd/tests",
        "nomd-win/src",
    ] {
        let dir = crates.join(dir);
        assert!(
            files.iter().any(|f| f.starts_with(&dir)),
            "no source read in {}",
            dir.display()
        );
    }
    assert!(files.contains(&helper), "{}", helper.display());

    let new = concat!("Command", "::new");
    let sought = [new, concat!("Command", " as "), concat!("Command", ">::")];
    let mut found = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        if file == &helper {
            assert_eq!(text.matches(new).count(), 1, "{}", file.display());
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            if sought.iter().any(|s| line.contains(s)) {
                found.push(format!("{}:{}: {}", file.display(), n + 1, line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "a process not made by nomd_core::process::command (#657):\n{}",
        found.join("\n")
    );
}
